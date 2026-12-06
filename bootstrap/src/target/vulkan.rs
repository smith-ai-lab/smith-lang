//! Vulkan 1.1 compute runtime with zero external Rust crate dependencies.
//!
//! Dynamically loads `libvulkan.so.1` on Linux (`dlopen`) or `vulkan-1.dll` on
//! Windows (`LoadLibraryA`). On macOS or any machine without a Vulkan loader or
//! ICD, [`VulkanContext::new`] returns `None` so callers fall back cleanly to
//! CPU execution.

use std::ffi::{c_char, c_void};
use std::ptr;

use super::spirv::CompiledKernel;

// Vulkan types.
type VkResult = i32;
type VkBool32 = u32;
type VkDeviceSize = u64;
type VkInstance = *mut c_void;
type VkPhysicalDevice = *mut c_void;
type VkDevice = *mut c_void;
type VkQueue = *mut c_void;
type VkCommandBuffer = *mut c_void;
type VkBuffer = u64;
type VkDeviceMemory = u64;
type VkShaderModule = u64;
type VkDescriptorSetLayout = u64;
type VkPipelineLayout = u64;
type VkPipeline = u64;
type VkDescriptorPool = u64;
type VkDescriptorSet = u64;
type VkCommandPool = u64;

// Vulkan constants.
const VK_SUCCESS: VkResult = 0;
const VK_API_VERSION_1_1: u32 = (1 << 22) | (1 << 12);
const VK_QUEUE_COMPUTE_BIT: u32 = 0x2;
const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: u32 = 0x2;
const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: u32 = 0x4;
const VK_BUFFER_USAGE_STORAGE_BUFFER_BIT: u32 = 0x20;
const VK_SHARING_MODE_EXCLUSIVE: u32 = 0;
const VK_DESCRIPTOR_TYPE_STORAGE_BUFFER: u32 = 7;
const VK_SHADER_STAGE_COMPUTE_BIT: u32 = 0x20;
const VK_PIPELINE_BIND_POINT_COMPUTE: u32 = 1;
const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: u32 = 0x2;
const VK_COMMAND_BUFFER_LEVEL_PRIMARY: u32 = 0;
const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: u32 = 0x1;
const VK_WHOLE_SIZE: VkDeviceSize = u64::MAX;
const VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT: u32 = 0x0000_0800;
const VK_PIPELINE_STAGE_HOST_BIT: u32 = 0x0000_4000;
const VK_ACCESS_SHADER_READ_BIT: u32 = 0x0000_0020;
const VK_ACCESS_SHADER_WRITE_BIT: u32 = 0x0000_0040;
const VK_ACCESS_HOST_READ_BIT: u32 = 0x0000_2000;

// Structure type constants.
const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: u32 = 3;
const VK_STRUCTURE_TYPE_SUBMIT_INFO: u32 = 4;
const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: u32 = 5;
const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: u32 = 12;
const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: u32 = 16;
const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: u32 = 18;
const VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO: u32 = 29;
const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: u32 = 30;
const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: u32 = 32;
const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: u32 = 33;
const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: u32 = 34;
const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: u32 = 35;
const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: u32 = 39;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
const VK_STRUCTURE_TYPE_MEMORY_BARRIER: u32 = 46;

const FEATURE_SHADER_FLOAT64: usize = 39;
const FEATURE_SHADER_INT64: usize = 40;

#[repr(C)]
struct VkApplicationInfo {
    s_type: u32,
    p_next: *const c_void,
    p_application_name: *const c_char,
    application_version: u32,
    p_engine_name: *const c_char,
    engine_version: u32,
    api_version: u32,
}

#[repr(C)]
struct VkInstanceCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    p_application_info: *const VkApplicationInfo,
    enabled_layer_count: u32,
    pp_enabled_layer_names: *const *const c_char,
    enabled_extension_count: u32,
    pp_enabled_extension_names: *const *const c_char,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkQueueFamilyProperties {
    queue_flags: u32,
    queue_count: u32,
    timestamp_valid_bits: u32,
    min_image_transfer_granularity: [u32; 3],
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkPhysicalDeviceFeatures {
    features: [VkBool32; 55],
}

impl Default for VkPhysicalDeviceFeatures {
    fn default() -> Self {
        Self { features: [0; 55] }
    }
}

#[repr(C)]
struct VkDeviceQueueCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    queue_family_index: u32,
    queue_count: u32,
    p_queue_priorities: *const f32,
}

#[repr(C)]
struct VkDeviceCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    queue_create_info_count: u32,
    p_queue_create_infos: *const VkDeviceQueueCreateInfo,
    enabled_layer_count: u32,
    pp_enabled_layer_names: *const *const c_char,
    enabled_extension_count: u32,
    pp_enabled_extension_names: *const *const c_char,
    p_enabled_features: *const VkPhysicalDeviceFeatures,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkMemoryType {
    property_flags: u32,
    heap_index: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkMemoryHeap {
    size: VkDeviceSize,
    flags: u32,
}

#[repr(C)]
#[derive(Default)]
struct VkPhysicalDeviceMemoryProperties {
    memory_type_count: u32,
    memory_types: [VkMemoryType; 32],
    memory_heap_count: u32,
    memory_heaps: [VkMemoryHeap; 16],
}

#[repr(C)]
struct VkBufferCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    size: VkDeviceSize,
    usage: u32,
    sharing_mode: u32,
    queue_family_index_count: u32,
    p_queue_family_indices: *const u32,
}

#[repr(C)]
#[derive(Default)]
struct VkMemoryRequirements {
    size: VkDeviceSize,
    alignment: VkDeviceSize,
    memory_type_bits: u32,
}

#[repr(C)]
struct VkMemoryAllocateInfo {
    s_type: u32,
    p_next: *const c_void,
    allocation_size: VkDeviceSize,
    memory_type_index: u32,
}

#[repr(C)]
struct VkShaderModuleCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    code_size: usize,
    p_code: *const u32,
}

#[repr(C)]
struct VkDescriptorSetLayoutBinding {
    binding: u32,
    descriptor_type: u32,
    descriptor_count: u32,
    stage_flags: u32,
    p_immutable_samplers: *const u64,
}

#[repr(C)]
struct VkDescriptorSetLayoutCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    binding_count: u32,
    p_bindings: *const VkDescriptorSetLayoutBinding,
}

#[repr(C)]
struct VkPipelineLayoutCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    set_layout_count: u32,
    p_set_layouts: *const VkDescriptorSetLayout,
    push_constant_range_count: u32,
    p_push_constant_ranges: *const c_void,
}

#[repr(C)]
struct VkPipelineShaderStageCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    stage: u32,
    module: VkShaderModule,
    p_name: *const c_char,
    p_specialization_info: *const c_void,
}

#[repr(C)]
struct VkComputePipelineCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    stage: VkPipelineShaderStageCreateInfo,
    layout: VkPipelineLayout,
    base_pipeline_handle: VkPipeline,
    base_pipeline_index: i32,
}

#[repr(C)]
struct VkDescriptorPoolSize {
    ty: u32,
    descriptor_count: u32,
}

#[repr(C)]
struct VkDescriptorPoolCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    max_sets: u32,
    pool_size_count: u32,
    p_pool_sizes: *const VkDescriptorPoolSize,
}

#[repr(C)]
struct VkDescriptorSetAllocateInfo {
    s_type: u32,
    p_next: *const c_void,
    descriptor_pool: VkDescriptorPool,
    descriptor_set_count: u32,
    p_set_layouts: *const VkDescriptorSetLayout,
}

#[repr(C)]
struct VkDescriptorBufferInfo {
    buffer: VkBuffer,
    offset: VkDeviceSize,
    range: VkDeviceSize,
}

#[repr(C)]
struct VkWriteDescriptorSet {
    s_type: u32,
    p_next: *const c_void,
    dst_set: VkDescriptorSet,
    dst_binding: u32,
    dst_array_element: u32,
    descriptor_count: u32,
    descriptor_type: u32,
    p_image_info: *const c_void,
    p_buffer_info: *const VkDescriptorBufferInfo,
    p_texel_buffer_view: *const u64,
}

#[repr(C)]
struct VkCommandPoolCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    queue_family_index: u32,
}

#[repr(C)]
struct VkCommandBufferAllocateInfo {
    s_type: u32,
    p_next: *const c_void,
    command_pool: VkCommandPool,
    level: u32,
    command_buffer_count: u32,
}

#[repr(C)]
struct VkCommandBufferBeginInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    p_inheritance_info: *const c_void,
}

#[repr(C)]
struct VkSubmitInfo {
    s_type: u32,
    p_next: *const c_void,
    wait_semaphore_count: u32,
    p_wait_semaphores: *const u64,
    p_wait_dst_stage_mask: *const u32,
    command_buffer_count: u32,
    p_command_buffers: *const VkCommandBuffer,
    signal_semaphore_count: u32,
    p_signal_semaphores: *const u64,
}

#[repr(C)]
struct VkMemoryBarrier {
    s_type: u32,
    p_next: *const c_void,
    src_access_mask: u32,
    dst_access_mask: u32,
}

// Vulkan function pointer types.
type PfnVoid = unsafe extern "system" fn();
type PfnGetInstanceProcAddr =
    unsafe extern "system" fn(VkInstance, *const c_char) -> Option<PfnVoid>;
type PfnGetDeviceProcAddr = unsafe extern "system" fn(VkDevice, *const c_char) -> Option<PfnVoid>;
type PfnCreateInstance = unsafe extern "system" fn(
    *const VkInstanceCreateInfo,
    *const c_void,
    *mut VkInstance,
) -> VkResult;
type PfnDestroyInstance = unsafe extern "system" fn(VkInstance, *const c_void);
type PfnEnumeratePhysicalDevices =
    unsafe extern "system" fn(VkInstance, *mut u32, *mut VkPhysicalDevice) -> VkResult;
type PfnGetPhysicalDeviceQueueFamilyProperties =
    unsafe extern "system" fn(VkPhysicalDevice, *mut u32, *mut VkQueueFamilyProperties);
type PfnGetPhysicalDeviceMemoryProperties =
    unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceMemoryProperties);
type PfnGetPhysicalDeviceFeatures =
    unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceFeatures);
type PfnCreateDevice = unsafe extern "system" fn(
    VkPhysicalDevice,
    *const VkDeviceCreateInfo,
    *const c_void,
    *mut VkDevice,
) -> VkResult;
type PfnDestroyDevice = unsafe extern "system" fn(VkDevice, *const c_void);
type PfnGetDeviceQueue = unsafe extern "system" fn(VkDevice, u32, u32, *mut VkQueue);
type PfnCreateBuffer = unsafe extern "system" fn(
    VkDevice,
    *const VkBufferCreateInfo,
    *const c_void,
    *mut VkBuffer,
) -> VkResult;
type PfnDestroyBuffer = unsafe extern "system" fn(VkDevice, VkBuffer, *const c_void);
type PfnGetBufferMemoryRequirements =
    unsafe extern "system" fn(VkDevice, VkBuffer, *mut VkMemoryRequirements);
type PfnAllocateMemory = unsafe extern "system" fn(
    VkDevice,
    *const VkMemoryAllocateInfo,
    *const c_void,
    *mut VkDeviceMemory,
) -> VkResult;
type PfnFreeMemory = unsafe extern "system" fn(VkDevice, VkDeviceMemory, *const c_void);
type PfnBindBufferMemory =
    unsafe extern "system" fn(VkDevice, VkBuffer, VkDeviceMemory, VkDeviceSize) -> VkResult;
type PfnMapMemory = unsafe extern "system" fn(
    VkDevice,
    VkDeviceMemory,
    VkDeviceSize,
    VkDeviceSize,
    u32,
    *mut *mut c_void,
) -> VkResult;
type PfnUnmapMemory = unsafe extern "system" fn(VkDevice, VkDeviceMemory);
type PfnCreateShaderModule = unsafe extern "system" fn(
    VkDevice,
    *const VkShaderModuleCreateInfo,
    *const c_void,
    *mut VkShaderModule,
) -> VkResult;
type PfnDestroyShaderModule = unsafe extern "system" fn(VkDevice, VkShaderModule, *const c_void);
type PfnCreateDescriptorSetLayout = unsafe extern "system" fn(
    VkDevice,
    *const VkDescriptorSetLayoutCreateInfo,
    *const c_void,
    *mut VkDescriptorSetLayout,
) -> VkResult;
type PfnDestroyDescriptorSetLayout =
    unsafe extern "system" fn(VkDevice, VkDescriptorSetLayout, *const c_void);
type PfnCreatePipelineLayout = unsafe extern "system" fn(
    VkDevice,
    *const VkPipelineLayoutCreateInfo,
    *const c_void,
    *mut VkPipelineLayout,
) -> VkResult;
type PfnDestroyPipelineLayout =
    unsafe extern "system" fn(VkDevice, VkPipelineLayout, *const c_void);
type PfnCreateComputePipelines = unsafe extern "system" fn(
    VkDevice,
    u64,
    u32,
    *const VkComputePipelineCreateInfo,
    *const c_void,
    *mut VkPipeline,
) -> VkResult;
type PfnDestroyPipeline = unsafe extern "system" fn(VkDevice, VkPipeline, *const c_void);
type PfnCreateDescriptorPool = unsafe extern "system" fn(
    VkDevice,
    *const VkDescriptorPoolCreateInfo,
    *const c_void,
    *mut VkDescriptorPool,
) -> VkResult;
type PfnDestroyDescriptorPool =
    unsafe extern "system" fn(VkDevice, VkDescriptorPool, *const c_void);
type PfnAllocateDescriptorSets = unsafe extern "system" fn(
    VkDevice,
    *const VkDescriptorSetAllocateInfo,
    *mut VkDescriptorSet,
) -> VkResult;
type PfnUpdateDescriptorSets =
    unsafe extern "system" fn(VkDevice, u32, *const VkWriteDescriptorSet, u32, *const c_void);
type PfnCreateCommandPool = unsafe extern "system" fn(
    VkDevice,
    *const VkCommandPoolCreateInfo,
    *const c_void,
    *mut VkCommandPool,
) -> VkResult;
type PfnDestroyCommandPool = unsafe extern "system" fn(VkDevice, VkCommandPool, *const c_void);
type PfnAllocateCommandBuffers = unsafe extern "system" fn(
    VkDevice,
    *const VkCommandBufferAllocateInfo,
    *mut VkCommandBuffer,
) -> VkResult;
type PfnFreeCommandBuffers =
    unsafe extern "system" fn(VkDevice, VkCommandPool, u32, *const VkCommandBuffer);
type PfnBeginCommandBuffer =
    unsafe extern "system" fn(VkCommandBuffer, *const VkCommandBufferBeginInfo) -> VkResult;
type PfnEndCommandBuffer = unsafe extern "system" fn(VkCommandBuffer) -> VkResult;
type PfnCmdBindPipeline = unsafe extern "system" fn(VkCommandBuffer, u32, VkPipeline);
type PfnCmdBindDescriptorSets = unsafe extern "system" fn(
    VkCommandBuffer,
    u32,
    VkPipelineLayout,
    u32,
    u32,
    *const VkDescriptorSet,
    u32,
    *const u32,
);
type PfnCmdDispatch = unsafe extern "system" fn(VkCommandBuffer, u32, u32, u32);
type PfnCmdPipelineBarrier = unsafe extern "system" fn(
    VkCommandBuffer,
    u32,
    u32,
    u32,
    u32,
    *const VkMemoryBarrier,
    u32,
    *const c_void,
    u32,
    *const c_void,
);
type PfnQueueSubmit = unsafe extern "system" fn(VkQueue, u32, *const VkSubmitInfo, u64) -> VkResult;
type PfnQueueWaitIdle = unsafe extern "system" fn(VkQueue) -> VkResult;

// Dynamic library loader.
#[cfg(target_os = "linux")]
mod loader {
    use std::ffi::{c_char, c_int, c_void};

    const RTLD_NOW: c_int = 0x2;

    unsafe extern "C" {
        fn dlopen(filename: *const c_char, flags: c_int) -> *mut c_void;
        fn dlsym(handle: *mut c_void, symbol: *const c_char) -> *mut c_void;
        fn dlclose(handle: *mut c_void) -> c_int;
    }

    pub struct Lib(*mut c_void);

    impl Lib {
        pub fn open() -> Option<Self> {
            let h = unsafe { dlopen(c"libvulkan.so.1".as_ptr(), RTLD_NOW) };
            if h.is_null() { None } else { Some(Self(h)) }
        }

        pub fn symbol(&self, name: &std::ffi::CStr) -> *mut c_void {
            unsafe { dlsym(self.0, name.as_ptr()) }
        }
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            unsafe {
                dlclose(self.0);
            }
        }
    }
}

#[cfg(target_os = "windows")]
mod loader {
    use std::ffi::c_void;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryA(lp_lib_file_name: *const u8) -> *mut c_void;
        fn GetProcAddress(h_module: *mut c_void, lp_proc_name: *const u8) -> *mut c_void;
        fn FreeLibrary(h_lib_module: *mut c_void) -> i32;
    }

    pub struct Lib(*mut c_void);

    impl Lib {
        pub fn open() -> Option<Self> {
            let h = unsafe { LoadLibraryA(b"vulkan-1.dll\0".as_ptr()) };
            if h.is_null() { None } else { Some(Self(h)) }
        }

        pub fn symbol(&self, name: &std::ffi::CStr) -> *mut c_void {
            unsafe { GetProcAddress(self.0, name.as_ptr().cast()) }
        }
    }

    impl Drop for Lib {
        fn drop(&mut self) {
            unsafe {
                FreeLibrary(self.0);
            }
        }
    }
}

#[cfg(not(any(target_os = "linux", target_os = "windows")))]
mod loader {
    use std::ffi::c_void;

    pub struct Lib;

    impl Lib {
        pub fn open() -> Option<Self> {
            None
        }

        pub fn symbol(&self, _name: &std::ffi::CStr) -> *mut c_void {
            std::ptr::null_mut()
        }
    }
}

macro_rules! load_inst_fn {
    ($get_proc:expr, $inst:expr, $name:literal, $ty:ty) => {{
        let raw = unsafe { ($get_proc)($inst, $name.as_ptr()) }?;
        unsafe { std::mem::transmute::<PfnVoid, $ty>(raw) }
    }};
}

macro_rules! load_dev_fn {
    ($get_proc:expr, $dev:expr, $name:literal, $ty:ty) => {{
        let raw = unsafe { ($get_proc)($dev, $name.as_ptr()) }?;
        unsafe { std::mem::transmute::<PfnVoid, $ty>(raw) }
    }};
}

/// A buffer residing in Vulkan device memory (`gpu.Buffer[T]`).
pub struct VulkanBuffer {
    buffer: VkBuffer,
    memory: VkDeviceMemory,
    size: usize,
}

impl VulkanBuffer {
    /// Size of the buffer in bytes.
    pub fn byte_len(&self) -> usize {
        self.size
    }
}

/// A compiled Vulkan compute pipeline ready to dispatch.
pub struct VulkanPipeline {
    shader_module: VkShaderModule,
    descriptor_set_layout: VkDescriptorSetLayout,
    pipeline_layout: VkPipelineLayout,
    pipeline: VkPipeline,
    binding_count: u32,
}

/// Transfer and dispatch counters for verifying resident GPU execution.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct TransferStats {
    pub uploads: usize,
    pub downloads: usize,
    pub dispatches: usize,
}

/// Live Vulkan 1.1+ compute context.
pub struct VulkanContext {
    _lib: loader::Lib,
    instance: VkInstance,
    device: VkDevice,
    queue: VkQueue,
    command_pool: VkCommandPool,
    mem_props: VkPhysicalDeviceMemoryProperties,
    supports_f64: bool,
    supports_i64: bool,
    stats: TransferStats,

    destroy_instance: PfnDestroyInstance,
    destroy_device: PfnDestroyDevice,
    create_buffer: PfnCreateBuffer,
    destroy_buffer: PfnDestroyBuffer,
    get_buffer_memory_requirements: PfnGetBufferMemoryRequirements,
    allocate_memory: PfnAllocateMemory,
    free_memory: PfnFreeMemory,
    bind_buffer_memory: PfnBindBufferMemory,
    map_memory: PfnMapMemory,
    unmap_memory: PfnUnmapMemory,
    create_shader_module: PfnCreateShaderModule,
    destroy_shader_module: PfnDestroyShaderModule,
    create_descriptor_set_layout: PfnCreateDescriptorSetLayout,
    destroy_descriptor_set_layout: PfnDestroyDescriptorSetLayout,
    create_pipeline_layout: PfnCreatePipelineLayout,
    destroy_pipeline_layout: PfnDestroyPipelineLayout,
    create_compute_pipelines: PfnCreateComputePipelines,
    destroy_pipeline: PfnDestroyPipeline,
    create_descriptor_pool: PfnCreateDescriptorPool,
    destroy_descriptor_pool: PfnDestroyDescriptorPool,
    allocate_descriptor_sets: PfnAllocateDescriptorSets,
    update_descriptor_sets: PfnUpdateDescriptorSets,
    destroy_command_pool: PfnDestroyCommandPool,
    allocate_command_buffers: PfnAllocateCommandBuffers,
    free_command_buffers: PfnFreeCommandBuffers,
    begin_command_buffer: PfnBeginCommandBuffer,
    end_command_buffer: PfnEndCommandBuffer,
    cmd_bind_pipeline: PfnCmdBindPipeline,
    cmd_bind_descriptor_sets: PfnCmdBindDescriptorSets,
    cmd_dispatch: PfnCmdDispatch,
    cmd_pipeline_barrier: PfnCmdPipelineBarrier,
    queue_submit: PfnQueueSubmit,
    queue_wait_idle: PfnQueueWaitIdle,
}

struct InstanceGuard(Option<(VkInstance, PfnDestroyInstance)>);

impl Drop for InstanceGuard {
    fn drop(&mut self) {
        if let Some((inst, destroy)) = self.0.take() {
            unsafe { destroy(inst, ptr::null()) };
        }
    }
}

struct DeviceGuard(Option<(VkDevice, PfnDestroyDevice)>);

impl Drop for DeviceGuard {
    fn drop(&mut self) {
        if let Some((dev, destroy)) = self.0.take() {
            unsafe { destroy(dev, ptr::null()) };
        }
    }
}

struct CommandPoolGuard(Option<(VkDevice, VkCommandPool, PfnDestroyCommandPool)>);

impl Drop for CommandPoolGuard {
    fn drop(&mut self) {
        if let Some((dev, pool, destroy)) = self.0.take() {
            unsafe { destroy(dev, pool, ptr::null()) };
        }
    }
}

impl VulkanContext {
    /// Attempts to initialize a Vulkan 1.1 compute device.
    /// Returns `None` on platforms without Vulkan or when no ICD is present.
    pub fn new() -> Option<Self> {
        let lib = loader::Lib::open()?;
        let get_inst_raw = lib.symbol(c"vkGetInstanceProcAddr");
        if get_inst_raw.is_null() {
            return None;
        }
        let get_inst_proc: PfnGetInstanceProcAddr = unsafe { std::mem::transmute(get_inst_raw) };

        let create_instance = load_inst_fn!(
            get_inst_proc,
            ptr::null_mut(),
            c"vkCreateInstance",
            PfnCreateInstance
        );

        let app_info = VkApplicationInfo {
            s_type: VK_STRUCTURE_TYPE_APPLICATION_INFO,
            p_next: ptr::null(),
            p_application_name: c"smith".as_ptr(),
            application_version: 1,
            p_engine_name: c"smith".as_ptr(),
            engine_version: 1,
            api_version: VK_API_VERSION_1_1,
        };
        let inst_info = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
        };

        let mut instance: VkInstance = ptr::null_mut();
        if unsafe { create_instance(&inst_info, ptr::null(), &mut instance) } != VK_SUCCESS
            || instance.is_null()
        {
            return None;
        }

        let destroy_instance = load_inst_fn!(
            get_inst_proc,
            instance,
            c"vkDestroyInstance",
            PfnDestroyInstance
        );

        // `lib` is moved into `init_device` and lives longer than `InstanceGuard`,
        // ensuring `vkDestroyInstance` never runs after `dlclose`/`FreeLibrary`.
        Self::init_device(lib, instance, get_inst_proc, destroy_instance)
    }

    fn init_device(
        lib: loader::Lib,
        instance: VkInstance,
        get_inst_proc: PfnGetInstanceProcAddr,
        destroy_instance: PfnDestroyInstance,
    ) -> Option<Self> {
        let mut inst_guard = InstanceGuard(Some((instance, destroy_instance)));
        let enum_phys = load_inst_fn!(
            get_inst_proc,
            instance,
            c"vkEnumeratePhysicalDevices",
            PfnEnumeratePhysicalDevices
        );
        let get_qfam = load_inst_fn!(
            get_inst_proc,
            instance,
            c"vkGetPhysicalDeviceQueueFamilyProperties",
            PfnGetPhysicalDeviceQueueFamilyProperties
        );
        let get_mem_props = load_inst_fn!(
            get_inst_proc,
            instance,
            c"vkGetPhysicalDeviceMemoryProperties",
            PfnGetPhysicalDeviceMemoryProperties
        );
        let get_features = load_inst_fn!(
            get_inst_proc,
            instance,
            c"vkGetPhysicalDeviceFeatures",
            PfnGetPhysicalDeviceFeatures
        );
        let create_device =
            load_inst_fn!(get_inst_proc, instance, c"vkCreateDevice", PfnCreateDevice);
        let get_dev_proc = load_inst_fn!(
            get_inst_proc,
            instance,
            c"vkGetDeviceProcAddr",
            PfnGetDeviceProcAddr
        );

        let mut dev_count: u32 = 0;
        if unsafe { enum_phys(instance, &mut dev_count, ptr::null_mut()) } != VK_SUCCESS
            || dev_count == 0
        {
            return None;
        }
        let mut phys_devs = vec![ptr::null_mut(); dev_count as usize];
        if unsafe { enum_phys(instance, &mut dev_count, phys_devs.as_mut_ptr()) } != VK_SUCCESS {
            return None;
        }

        // Find a physical device with a compute queue family.
        let mut chosen: Option<(VkPhysicalDevice, u32)> = None;
        for phys in phys_devs {
            let mut q_count: u32 = 0;
            unsafe { get_qfam(phys, &mut q_count, ptr::null_mut()) };
            if q_count == 0 {
                continue;
            }
            let mut qfams = vec![VkQueueFamilyProperties::default(); q_count as usize];
            unsafe { get_qfam(phys, &mut q_count, qfams.as_mut_ptr()) };
            if let Some((idx, _)) = qfams
                .iter()
                .enumerate()
                .find(|(_, q)| (q.queue_flags & VK_QUEUE_COMPUTE_BIT) != 0)
            {
                chosen = Some((phys, idx as u32));
                break;
            }
        }
        let (phys_dev, queue_family_index) = chosen?;

        let mut avail_features = VkPhysicalDeviceFeatures::default();
        unsafe { get_features(phys_dev, &mut avail_features) };
        let supports_f64 = avail_features.features[FEATURE_SHADER_FLOAT64] != 0;
        let supports_i64 = avail_features.features[FEATURE_SHADER_INT64] != 0;
        let mut enabled_features = VkPhysicalDeviceFeatures::default();
        if supports_f64 {
            enabled_features.features[FEATURE_SHADER_FLOAT64] = 1;
        }
        if supports_i64 {
            enabled_features.features[FEATURE_SHADER_INT64] = 1;
        }

        let priority: f32 = 1.0;
        let queue_info = VkDeviceQueueCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_family_index,
            queue_count: 1,
            p_queue_priorities: &priority,
        };
        let dev_info = VkDeviceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            queue_create_info_count: 1,
            p_queue_create_infos: &queue_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: 0,
            pp_enabled_extension_names: ptr::null(),
            p_enabled_features: &enabled_features,
        };
        let mut device: VkDevice = ptr::null_mut();
        if unsafe { create_device(phys_dev, &dev_info, ptr::null(), &mut device) } != VK_SUCCESS
            || device.is_null()
        {
            return None;
        }

        let mut mem_props = VkPhysicalDeviceMemoryProperties::default();
        unsafe { get_mem_props(phys_dev, &mut mem_props) };

        let destroy_device =
            load_dev_fn!(get_dev_proc, device, c"vkDestroyDevice", PfnDestroyDevice);
        let mut dev_guard = DeviceGuard(Some((device, destroy_device)));

        let get_device_queue =
            load_dev_fn!(get_dev_proc, device, c"vkGetDeviceQueue", PfnGetDeviceQueue);
        let create_command_pool = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCreateCommandPool",
            PfnCreateCommandPool
        );
        let destroy_command_pool = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkDestroyCommandPool",
            PfnDestroyCommandPool
        );

        let mut queue: VkQueue = ptr::null_mut();
        unsafe { get_device_queue(device, queue_family_index, 0, &mut queue) };

        let cp_info = VkCommandPoolCreateInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT,
            queue_family_index,
        };
        let mut command_pool: VkCommandPool = 0;
        if unsafe { create_command_pool(device, &cp_info, ptr::null(), &mut command_pool) }
            != VK_SUCCESS
        {
            return None;
        }
        let mut pool_guard = CommandPoolGuard(Some((device, command_pool, destroy_command_pool)));

        let create_buffer = load_dev_fn!(get_dev_proc, device, c"vkCreateBuffer", PfnCreateBuffer);
        let destroy_buffer =
            load_dev_fn!(get_dev_proc, device, c"vkDestroyBuffer", PfnDestroyBuffer);
        let get_buffer_memory_requirements = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkGetBufferMemoryRequirements",
            PfnGetBufferMemoryRequirements
        );
        let allocate_memory =
            load_dev_fn!(get_dev_proc, device, c"vkAllocateMemory", PfnAllocateMemory);
        let free_memory = load_dev_fn!(get_dev_proc, device, c"vkFreeMemory", PfnFreeMemory);
        let bind_buffer_memory = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkBindBufferMemory",
            PfnBindBufferMemory
        );
        let map_memory = load_dev_fn!(get_dev_proc, device, c"vkMapMemory", PfnMapMemory);
        let unmap_memory = load_dev_fn!(get_dev_proc, device, c"vkUnmapMemory", PfnUnmapMemory);
        let create_shader_module = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCreateShaderModule",
            PfnCreateShaderModule
        );
        let destroy_shader_module = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkDestroyShaderModule",
            PfnDestroyShaderModule
        );
        let create_descriptor_set_layout = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCreateDescriptorSetLayout",
            PfnCreateDescriptorSetLayout
        );
        let destroy_descriptor_set_layout = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkDestroyDescriptorSetLayout",
            PfnDestroyDescriptorSetLayout
        );
        let create_pipeline_layout = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCreatePipelineLayout",
            PfnCreatePipelineLayout
        );
        let destroy_pipeline_layout = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkDestroyPipelineLayout",
            PfnDestroyPipelineLayout
        );
        let create_compute_pipelines = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCreateComputePipelines",
            PfnCreateComputePipelines
        );
        let destroy_pipeline = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkDestroyPipeline",
            PfnDestroyPipeline
        );
        let create_descriptor_pool = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCreateDescriptorPool",
            PfnCreateDescriptorPool
        );
        let destroy_descriptor_pool = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkDestroyDescriptorPool",
            PfnDestroyDescriptorPool
        );
        let allocate_descriptor_sets = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkAllocateDescriptorSets",
            PfnAllocateDescriptorSets
        );
        let update_descriptor_sets = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkUpdateDescriptorSets",
            PfnUpdateDescriptorSets
        );
        let allocate_command_buffers = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkAllocateCommandBuffers",
            PfnAllocateCommandBuffers
        );
        let free_command_buffers = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkFreeCommandBuffers",
            PfnFreeCommandBuffers
        );
        let begin_command_buffer = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkBeginCommandBuffer",
            PfnBeginCommandBuffer
        );
        let end_command_buffer = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkEndCommandBuffer",
            PfnEndCommandBuffer
        );
        let cmd_bind_pipeline = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCmdBindPipeline",
            PfnCmdBindPipeline
        );
        let cmd_bind_descriptor_sets = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCmdBindDescriptorSets",
            PfnCmdBindDescriptorSets
        );
        let cmd_dispatch = load_dev_fn!(get_dev_proc, device, c"vkCmdDispatch", PfnCmdDispatch);
        let cmd_pipeline_barrier = load_dev_fn!(
            get_dev_proc,
            device,
            c"vkCmdPipelineBarrier",
            PfnCmdPipelineBarrier
        );
        let queue_submit = load_dev_fn!(get_dev_proc, device, c"vkQueueSubmit", PfnQueueSubmit);
        let queue_wait_idle =
            load_dev_fn!(get_dev_proc, device, c"vkQueueWaitIdle", PfnQueueWaitIdle);

        // All handles and function pointers are initialized; disarm cleanup guards.
        pool_guard.0 = None;
        dev_guard.0 = None;
        inst_guard.0 = None;

        Some(Self {
            _lib: lib,
            instance,
            device,
            queue,
            command_pool,
            mem_props,
            supports_f64,
            supports_i64,
            stats: TransferStats::default(),
            destroy_instance,
            destroy_device,
            create_buffer,
            destroy_buffer,
            get_buffer_memory_requirements,
            allocate_memory,
            free_memory,
            bind_buffer_memory,
            map_memory,
            unmap_memory,
            create_shader_module,
            destroy_shader_module,
            create_descriptor_set_layout,
            destroy_descriptor_set_layout,
            create_pipeline_layout,
            destroy_pipeline_layout,
            create_compute_pipelines,
            destroy_pipeline,
            create_descriptor_pool,
            destroy_descriptor_pool,
            allocate_descriptor_sets,
            update_descriptor_sets,
            destroy_command_pool,
            allocate_command_buffers,
            free_command_buffers,
            begin_command_buffer,
            end_command_buffer,
            cmd_bind_pipeline,
            cmd_bind_descriptor_sets,
            cmd_dispatch,
            cmd_pipeline_barrier,
            queue_submit,
            queue_wait_idle,
        })
    }

    /// Whether the Vulkan device supports `shaderFloat64`.
    pub fn supports_f64(&self) -> bool {
        self.supports_f64
    }

    /// Whether the Vulkan device supports `shaderInt64`.
    pub fn supports_i64(&self) -> bool {
        self.supports_i64
    }

    /// Host-to-device upload, device-to-host download, and kernel dispatch counts.
    pub fn stats(&self) -> TransferStats {
        self.stats
    }

    fn find_memory_type(&self, type_bits: u32, required: u32) -> Option<u32> {
        (0..self.mem_props.memory_type_count).find(|&i| {
            (type_bits & (1 << i)) != 0
                && (self.mem_props.memory_types[i as usize].property_flags & required) == required
        })
    }

    /// Allocates a device storage buffer of `byte_len` bytes (at least 4 bytes).
    pub fn alloc_buffer(&self, byte_len: usize) -> Result<VulkanBuffer, String> {
        let alloc_size = byte_len.max(4) as VkDeviceSize;
        let buf_info = VkBufferCreateInfo {
            s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            size: alloc_size,
            usage: VK_BUFFER_USAGE_STORAGE_BUFFER_BIT,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
        };
        let mut buffer: VkBuffer = 0;
        let res = unsafe { (self.create_buffer)(self.device, &buf_info, ptr::null(), &mut buffer) };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateBuffer failed: {res}"));
        }

        let mut req = VkMemoryRequirements::default();
        unsafe { (self.get_buffer_memory_requirements)(self.device, buffer, &mut req) };

        let Some(mem_idx) = self.find_memory_type(
            req.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        ) else {
            unsafe { (self.destroy_buffer)(self.device, buffer, ptr::null()) };
            return Err("no HOST_VISIBLE | HOST_COHERENT Vulkan memory type found".to_string());
        };

        let alloc_info = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: req.size,
            memory_type_index: mem_idx,
        };
        let mut memory: VkDeviceMemory = 0;
        let res =
            unsafe { (self.allocate_memory)(self.device, &alloc_info, ptr::null(), &mut memory) };
        if res != VK_SUCCESS {
            unsafe { (self.destroy_buffer)(self.device, buffer, ptr::null()) };
            return Err(format!("vkAllocateMemory failed: {res}"));
        }

        let res = unsafe { (self.bind_buffer_memory)(self.device, buffer, memory, 0) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_memory)(self.device, memory, ptr::null());
                (self.destroy_buffer)(self.device, buffer, ptr::null());
            }
            return Err(format!("vkBindBufferMemory failed: {res}"));
        }

        Ok(VulkanBuffer {
            buffer,
            memory,
            size: byte_len,
        })
    }

    /// Uploads host bytes into a new resident device buffer.
    pub fn upload(&mut self, data: &[u8]) -> Result<VulkanBuffer, String> {
        let buf = self.alloc_buffer(data.len())?;
        if !data.is_empty() {
            let mut mapped: *mut c_void = ptr::null_mut();
            let res = unsafe {
                (self.map_memory)(
                    self.device,
                    buf.memory,
                    0,
                    data.len() as VkDeviceSize,
                    0,
                    &mut mapped,
                )
            };
            if res != VK_SUCCESS {
                self.destroy_buffer(buf);
                return Err(format!("vkMapMemory (upload) failed: {res}"));
            }
            unsafe {
                ptr::copy_nonoverlapping(data.as_ptr(), mapped.cast::<u8>(), data.len());
                (self.unmap_memory)(self.device, buf.memory);
            }
        }
        self.stats.uploads += 1;
        Ok(buf)
    }

    /// Downloads bytes from a resident device buffer back to host memory.
    pub fn download(&mut self, buf: &VulkanBuffer) -> Result<Vec<u8>, String> {
        let mut out = vec![0u8; buf.size];
        if !out.is_empty() {
            let mut mapped: *mut c_void = ptr::null_mut();
            let res = unsafe {
                (self.map_memory)(
                    self.device,
                    buf.memory,
                    0,
                    buf.size as VkDeviceSize,
                    0,
                    &mut mapped,
                )
            };
            if res != VK_SUCCESS {
                return Err(format!("vkMapMemory (download) failed: {res}"));
            }
            unsafe {
                ptr::copy_nonoverlapping(mapped.cast::<u8>(), out.as_mut_ptr(), buf.size);
                (self.unmap_memory)(self.device, buf.memory);
            }
        }
        self.stats.downloads += 1;
        Ok(out)
    }

    /// Destroys a device buffer and frees its device memory.
    pub fn destroy_buffer(&self, buf: VulkanBuffer) {
        unsafe {
            (self.destroy_buffer)(self.device, buf.buffer, ptr::null());
            (self.free_memory)(self.device, buf.memory, ptr::null());
        }
    }

    /// Compiles a SPIR-V 1.3 compute shader into a Vulkan compute pipeline.
    pub fn compile_pipeline(&self, kernel: &CompiledKernel) -> Result<VulkanPipeline, String> {
        if kernel.uses_f64() && !self.supports_f64 {
            return Err("Vulkan device does not support shaderFloat64".to_string());
        }
        if kernel.uses_i64() && !self.supports_i64 {
            return Err("Vulkan device does not support shaderInt64".to_string());
        }
        let binding_count = kernel.binding_count();

        let sm_info = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: kernel.words.len() * 4,
            p_code: kernel.words.as_ptr(),
        };
        let mut shader_module: VkShaderModule = 0;
        let res = unsafe {
            (self.create_shader_module)(self.device, &sm_info, ptr::null(), &mut shader_module)
        };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateShaderModule failed: {res}"));
        }

        let bindings: Vec<VkDescriptorSetLayoutBinding> = (0..binding_count)
            .map(|b| VkDescriptorSetLayoutBinding {
                binding: b,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                p_immutable_samplers: ptr::null(),
            })
            .collect();
        let dsl_info = VkDescriptorSetLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count,
            p_bindings: bindings.as_ptr(),
        };
        let mut descriptor_set_layout: VkDescriptorSetLayout = 0;
        let res = unsafe {
            (self.create_descriptor_set_layout)(
                self.device,
                &dsl_info,
                ptr::null(),
                &mut descriptor_set_layout,
            )
        };
        if res != VK_SUCCESS {
            unsafe { (self.destroy_shader_module)(self.device, shader_module, ptr::null()) };
            return Err(format!("vkCreateDescriptorSetLayout failed: {res}"));
        }

        let pl_info = VkPipelineLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            set_layout_count: 1,
            p_set_layouts: &descriptor_set_layout,
            push_constant_range_count: 0,
            p_push_constant_ranges: ptr::null(),
        };
        let mut pipeline_layout: VkPipelineLayout = 0;
        let res = unsafe {
            (self.create_pipeline_layout)(self.device, &pl_info, ptr::null(), &mut pipeline_layout)
        };
        if res != VK_SUCCESS {
            unsafe {
                (self.destroy_descriptor_set_layout)(
                    self.device,
                    descriptor_set_layout,
                    ptr::null(),
                );
                (self.destroy_shader_module)(self.device, shader_module, ptr::null());
            }
            return Err(format!("vkCreatePipelineLayout failed: {res}"));
        }

        let cp_info = VkComputePipelineCreateInfo {
            s_type: VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            stage: VkPipelineShaderStageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: VK_SHADER_STAGE_COMPUTE_BIT,
                module: shader_module,
                p_name: c"main".as_ptr(),
                p_specialization_info: ptr::null(),
            },
            layout: pipeline_layout,
            base_pipeline_handle: 0,
            base_pipeline_index: -1,
        };
        let mut pipeline: VkPipeline = 0;
        let res = unsafe {
            (self.create_compute_pipelines)(self.device, 0, 1, &cp_info, ptr::null(), &mut pipeline)
        };
        if res != VK_SUCCESS {
            unsafe {
                (self.destroy_pipeline_layout)(self.device, pipeline_layout, ptr::null());
                (self.destroy_descriptor_set_layout)(
                    self.device,
                    descriptor_set_layout,
                    ptr::null(),
                );
                (self.destroy_shader_module)(self.device, shader_module, ptr::null());
            }
            return Err(format!("vkCreateComputePipelines failed: {res}"));
        }

        Ok(VulkanPipeline {
            shader_module,
            descriptor_set_layout,
            pipeline_layout,
            pipeline,
            binding_count,
        })
    }

    /// Destroys a compiled Vulkan compute pipeline.
    pub fn destroy_pipeline(&self, p: VulkanPipeline) {
        unsafe {
            (self.destroy_pipeline)(self.device, p.pipeline, ptr::null());
            (self.destroy_pipeline_layout)(self.device, p.pipeline_layout, ptr::null());
            (self.destroy_descriptor_set_layout)(self.device, p.descriptor_set_layout, ptr::null());
            (self.destroy_shader_module)(self.device, p.shader_module, ptr::null());
        }
    }

    /// Dispatches `pipeline` over resident `buffers` without any host copies.
    pub fn dispatch(
        &mut self,
        pipeline: &VulkanPipeline,
        buffers: &[&VulkanBuffer],
        groups: (u32, u32, u32),
    ) -> Result<(), String> {
        if buffers.len() as u32 != pipeline.binding_count {
            return Err(format!(
                "pipeline expects {} buffer bindings, got {}",
                pipeline.binding_count,
                buffers.len()
            ));
        }

        let pool_size = VkDescriptorPoolSize {
            ty: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
            descriptor_count: pipeline.binding_count,
        };
        let dp_info = VkDescriptorPoolCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            max_sets: 1,
            pool_size_count: 1,
            p_pool_sizes: &pool_size,
        };
        let mut desc_pool: VkDescriptorPool = 0;
        let res = unsafe {
            (self.create_descriptor_pool)(self.device, &dp_info, ptr::null(), &mut desc_pool)
        };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateDescriptorPool failed: {res}"));
        }

        let ds_alloc = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: ptr::null(),
            descriptor_pool: desc_pool,
            descriptor_set_count: 1,
            p_set_layouts: &pipeline.descriptor_set_layout,
        };
        let mut desc_set: VkDescriptorSet = 0;
        let res = unsafe { (self.allocate_descriptor_sets)(self.device, &ds_alloc, &mut desc_set) };
        if res != VK_SUCCESS {
            unsafe { (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null()) };
            return Err(format!("vkAllocateDescriptorSets failed: {res}"));
        }

        let buf_infos: Vec<VkDescriptorBufferInfo> = buffers
            .iter()
            .map(|b| VkDescriptorBufferInfo {
                buffer: b.buffer,
                offset: 0,
                range: VK_WHOLE_SIZE,
            })
            .collect();
        let writes: Vec<VkWriteDescriptorSet> = buf_infos
            .iter()
            .enumerate()
            .map(|(i, bi)| VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: desc_set,
                dst_binding: i as u32,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                p_image_info: ptr::null(),
                p_buffer_info: bi,
                p_texel_buffer_view: ptr::null(),
            })
            .collect();
        unsafe {
            (self.update_descriptor_sets)(
                self.device,
                writes.len() as u32,
                writes.as_ptr(),
                0,
                ptr::null(),
            );
        }

        let cb_alloc = VkCommandBufferAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
            p_next: ptr::null(),
            command_pool: self.command_pool,
            level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
            command_buffer_count: 1,
        };
        let mut cmd: VkCommandBuffer = ptr::null_mut();
        let res = unsafe { (self.allocate_command_buffers)(self.device, &cb_alloc, &mut cmd) };
        if res != VK_SUCCESS {
            unsafe { (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null()) };
            return Err(format!("vkAllocateCommandBuffers failed: {res}"));
        }

        let begin = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            p_inheritance_info: ptr::null(),
        };
        let res = unsafe { (self.begin_command_buffer)(cmd, &begin) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd);
                (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null());
            }
            return Err(format!("vkBeginCommandBuffer failed: {res}"));
        }

        unsafe {
            (self.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipeline.pipeline);
            (self.cmd_bind_descriptor_sets)(
                cmd,
                VK_PIPELINE_BIND_POINT_COMPUTE,
                pipeline.pipeline_layout,
                0,
                1,
                &desc_set,
                0,
                ptr::null(),
            );
            (self.cmd_dispatch)(cmd, groups.0, groups.1, groups.2);
            let barrier = VkMemoryBarrier {
                s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                p_next: ptr::null(),
                src_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
                dst_access_mask: VK_ACCESS_SHADER_READ_BIT | VK_ACCESS_HOST_READ_BIT,
            };
            (self.cmd_pipeline_barrier)(
                cmd,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT | VK_PIPELINE_STAGE_HOST_BIT,
                0,
                1,
                &barrier,
                0,
                ptr::null(),
                0,
                ptr::null(),
            );
        }

        let res = unsafe { (self.end_command_buffer)(cmd) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd);
                (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null());
            }
            return Err(format!("vkEndCommandBuffer failed: {res}"));
        }

        let submit = VkSubmitInfo {
            s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
            p_next: ptr::null(),
            wait_semaphore_count: 0,
            p_wait_semaphores: ptr::null(),
            p_wait_dst_stage_mask: ptr::null(),
            command_buffer_count: 1,
            p_command_buffers: &cmd,
            signal_semaphore_count: 0,
            p_signal_semaphores: ptr::null(),
        };
        let submit_res = unsafe { (self.queue_submit)(self.queue, 1, &submit, 0) };
        let wait_res = if submit_res == VK_SUCCESS {
            unsafe { (self.queue_wait_idle)(self.queue) }
        } else {
            submit_res
        };

        unsafe {
            (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd);
            (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null());
        }

        if wait_res != VK_SUCCESS {
            return Err(format!(
                "vkQueueSubmit / vkQueueWaitIdle failed: {wait_res}"
            ));
        }

        self.stats.dispatches += 1;
        Ok(())
    }

    /// Convenience one-shot execution: uploads `inputs`, compiles & dispatches
    /// `kernel`, downloads the output buffer, and cleans up temporary resources.
    pub fn run_kernel(
        &mut self,
        kernel: &CompiledKernel,
        inputs: &[&[u8]],
    ) -> Result<Vec<u8>, String> {
        let pipeline = self.compile_pipeline(kernel)?;
        let mut dev_inputs = Vec::with_capacity(inputs.len());
        for bytes in inputs {
            match self.upload(bytes) {
                Ok(buf) => dev_inputs.push(buf),
                Err(e) => {
                    for b in dev_inputs {
                        self.destroy_buffer(b);
                    }
                    self.destroy_pipeline(pipeline);
                    return Err(e);
                }
            }
        }
        let out_bytes =
            (kernel.spec.output.len as usize) * (kernel.spec.output.element.byte_stride() as usize);
        let dev_out = match self.alloc_buffer(out_bytes) {
            Ok(buf) => buf,
            Err(e) => {
                for b in dev_inputs {
                    self.destroy_buffer(b);
                }
                self.destroy_pipeline(pipeline);
                return Err(e);
            }
        };

        let mut refs: Vec<&VulkanBuffer> = dev_inputs.iter().collect();
        refs.push(&dev_out);
        let dispatch_res = self.dispatch(&pipeline, &refs, kernel.dispatch_groups());
        let output = match dispatch_res {
            Ok(()) => self.download(&dev_out),
            Err(e) => Err(e),
        };

        for b in dev_inputs {
            self.destroy_buffer(b);
        }
        self.destroy_buffer(dev_out);
        self.destroy_pipeline(pipeline);
        output
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        unsafe {
            (self.destroy_command_pool)(self.device, self.command_pool, ptr::null());
            (self.destroy_device)(self.device, ptr::null());
            (self.destroy_instance)(self.instance, ptr::null());
        }
    }
}
