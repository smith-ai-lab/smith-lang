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

pub use super::vulkan::TransferStats;

#[cfg(target_os = "macos")]
mod imp {
    use std::ffi::{CStr, CString, c_char, c_int, c_void};
    use std::ptr;
    use std::sync::Arc;

    use super::super::msl::CompiledMslKernel;
    use super::TransferStats;

    type Id = *mut c_void;
    type Sel = *mut c_void;

    const RTLD_NOW: c_int = 0x2;
    /// `MTLResourceStorageModeShared` (0 << 4 = 0): CPU and GPU share unified memory.
    const MTL_RESOURCE_STORAGE_MODE_SHARED: usize = 0;
    /// `MTLCommandBufferStatusError`.
    const MTL_COMMAND_BUFFER_STATUS_ERROR: usize = 5;

    #[repr(C)]
    #[derive(Clone, Copy, Debug)]
    struct MtlSize {
        width: usize,
        height: usize,
        depth: usize,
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

    struct MetalLibs {
        metal_handle: *mut c_void,
        objc_handle: *mut c_void,
        create_system_default_device: FnCreateSystemDefaultDevice,
        objc_get_class: FnObjcGetClass,
        sel_register_name: FnSelRegisterName,
        objc_msg_send: *const c_void,
        autorelease_push: FnAutoreleasePush,
        autorelease_pop: FnAutoreleasePop,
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

            let sel_register_name =
                unsafe { std::mem::transmute::<*mut c_void, FnSelRegisterName>(sel_reg_raw) };
            let sel_release = unsafe { sel_register_name(c"release".as_ptr()) };

            Some(Arc::new(Self {
                metal_handle,
                objc_handle,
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

    /// Live Metal compute context backed by `Metal.framework` and `libobjc.A.dylib`.
    pub struct MetalContext {
        libs: Arc<MetalLibs>,
        device: Id,
        command_queue: Id,
        device_name: String,
        stats: TransferStats,
    }

    impl MetalContext {
        /// Attempts to initialize the system default Metal GPU device.
        /// Returns `None` when no Metal device is available.
        pub fn new() -> Option<Self> {
            let libs = MetalLibs::load()?;
            let (device_raw, queue_raw, device_name) = {
                let _pool = AutoreleasePool::new(&libs);

                let device_raw = unsafe { (libs.create_system_default_device)() };
                if device_raw.is_null() {
                    return None;
                }
                let device = OwnedObjc::new(Arc::clone(&libs), device_raw);

                let sel_name = libs.sel(c"name");
                let name_ns = unsafe { libs.msg_id(device.raw(), sel_name) };
                let device_name = libs.ns_string_to_rust(name_ns);

                let sel_queue = libs.sel(c"newCommandQueue");
                let queue_raw = unsafe { libs.msg_id(device.raw(), sel_queue) };
                if queue_raw.is_null() {
                    return None;
                }
                let queue = OwnedObjc::new(Arc::clone(&libs), queue_raw);
                (device.into_raw(), queue.into_raw(), device_name)
            };

            Some(Self {
                libs,
                device: device_raw,
                command_queue: queue_raw,
                device_name,
                stats: TransferStats::default(),
            })
        }

        /// Name of the active Metal GPU device.
        pub fn device_name(&self) -> &str {
            &self.device_name
        }

        /// Returns upload, download, and dispatch counters.
        pub fn stats(&self) -> TransferStats {
            self.stats
        }

        /// Resets transfer and dispatch counters.
        pub fn reset_stats(&mut self) {
            self.stats = TransferStats::default();
        }

        /// Allocates an uninitialized buffer in `MTLResourceStorageModeShared`
        /// unified memory.
        pub fn alloc_buffer(&self, size: usize) -> Result<MetalBuffer, String> {
            let _pool = AutoreleasePool::new(&self.libs);
            let alloc_len = size.max(4);
            let sel_new_buf = self.libs.sel(c"newBufferWithLength:options:");
            let raw = unsafe {
                self.libs.msg_new_buffer(
                    self.device,
                    sel_new_buf,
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
            let sel_contents = self.libs.sel(c"contents");
            let contents = unsafe { self.libs.msg_ptr(owned.raw(), sel_contents) }.cast::<u8>();
            if contents.is_null() {
                return Err("MTLBuffer contents returned nil".to_string());
            }
            Ok(MetalBuffer {
                libs: Arc::clone(&self.libs),
                buffer: owned.into_raw(),
                contents,
                size,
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

        /// Reads bytes out of a shared unified memory buffer.
        pub fn download(&mut self, buf: &MetalBuffer) -> Result<Vec<u8>, String> {
            let out = buf.as_slice().to_vec();
            self.stats.downloads += 1;
            Ok(out)
        }

        /// Releases a Metal buffer (equivalent to `drop(buf)`).
        pub fn destroy_buffer(&self, buf: MetalBuffer) {
            drop(buf);
        }

        /// Compiles an MSL compute kernel into a `MetalPipeline`.
        pub fn compile_pipeline(
            &self,
            kernel: &CompiledMslKernel,
        ) -> Result<MetalPipeline, String> {
            let _pool = AutoreleasePool::new(&self.libs);

            let src_ns = self.libs.ns_string(&kernel.source)?;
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
                    "Metal MSL compilation failed for `{}`: {}",
                    kernel.entry_point,
                    self.libs.error_description(err)
                ));
            }
            let lib = OwnedObjc::new(Arc::clone(&self.libs), lib_raw);

            let fn_name_ns = self.libs.ns_string(&kernel.entry_point)?;
            let sel_new_fn = self.libs.sel(c"newFunctionWithName:");
            let func_raw = unsafe { self.libs.msg_id_id(lib.raw(), sel_new_fn, fn_name_ns) };
            if func_raw.is_null() {
                return Err(format!(
                    "Metal entry point `{}` not found in compiled library",
                    kernel.entry_point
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
                    "Metal compute pipeline creation failed for `{}`: {}",
                    kernel.entry_point,
                    self.libs.error_description(pipe_err)
                ));
            }
            let state = OwnedObjc::new(Arc::clone(&self.libs), state_raw);

            Ok(MetalPipeline {
                libs: Arc::clone(&self.libs),
                state: state.into_raw(),
                binding_count: kernel.binding_count(),
            })
        }

        /// Releases a compiled Metal compute pipeline (equivalent to `drop(p)`).
        pub fn destroy_pipeline(&self, p: MetalPipeline) {
            drop(p);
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
            let _pool = AutoreleasePool::new(&self.libs);

            let sel_cmd_buf = self.libs.sel(c"commandBuffer");
            let cmd_buf = unsafe { self.libs.msg_id(self.command_queue, sel_cmd_buf) };
            if cmd_buf.is_null() {
                return Err("MTLCommandQueue commandBuffer returned nil".to_string());
            }

            let sel_enc = self.libs.sel(c"computeCommandEncoder");
            let encoder = unsafe { self.libs.msg_id(cmd_buf, sel_enc) };
            if encoder.is_null() {
                return Err("MTLCommandBuffer computeCommandEncoder returned nil".to_string());
            }

            let sel_set_pipe = self.libs.sel(c"setComputePipelineState:");
            let sel_set_buf = self.libs.sel(c"setBuffer:offset:atIndex:");
            let sel_dispatch = self
                .libs
                .sel(c"dispatchThreadgroups:threadsPerThreadgroup:");
            let sel_end = self.libs.sel(c"endEncoding");
            let sel_commit = self.libs.sel(c"commit");
            let sel_wait = self.libs.sel(c"waitUntilCompleted");
            let sel_status = self.libs.sel(c"status");
            let sel_error = self.libs.sel(c"error");

            unsafe {
                self.libs.msg_void_id(encoder, sel_set_pipe, pipeline.state);
                for (i, buf) in inputs.iter().enumerate() {
                    self.libs
                        .msg_set_buffer(encoder, sel_set_buf, buf.buffer, 0, i);
                }
                self.libs
                    .msg_set_buffer(encoder, sel_set_buf, output.buffer, 0, inputs.len());
                self.libs.msg_dispatch_threadgroups(
                    encoder,
                    sel_dispatch,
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
                self.libs.msg_void(encoder, sel_end);
                self.libs.msg_void(cmd_buf, sel_commit);
                self.libs.msg_void(cmd_buf, sel_wait);
            }

            let status = unsafe { self.libs.msg_usize(cmd_buf, sel_status) };
            if status == MTL_COMMAND_BUFFER_STATUS_ERROR {
                let err = unsafe { self.libs.msg_id(cmd_buf, sel_error) };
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
            self.dispatch(
                &pipeline,
                &refs,
                &mut dev_out,
                kernel.dispatch_groups(),
                kernel.threads_per_threadgroup(),
            )?;
            self.download(&dev_out)
        }
    }

    impl Drop for MetalContext {
        fn drop(&mut self) {
            // Release Metal objects BEFORE `self.libs` (Arc<MetalLibs>) drops,
            // guaranteeing `dlclose` never runs before `release`.
            unsafe {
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
    use super::TransferStats;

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

        pub fn stats(&self) -> TransferStats {
            TransferStats::default()
        }

        pub fn reset_stats(&mut self) {}

        pub fn alloc_buffer(&self, _size: usize) -> Result<MetalBuffer, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn upload(&mut self, _data: &[u8]) -> Result<MetalBuffer, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn download(&mut self, _buf: &MetalBuffer) -> Result<Vec<u8>, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn destroy_buffer(&self, _buf: MetalBuffer) {}

        pub fn compile_pipeline(
            &self,
            _kernel: &CompiledMslKernel,
        ) -> Result<MetalPipeline, String> {
            Err("Metal is only available on macOS".to_string())
        }

        pub fn destroy_pipeline(&self, _p: MetalPipeline) {}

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
    }
}

pub use imp::{MetalBuffer, MetalContext, MetalPipeline};
