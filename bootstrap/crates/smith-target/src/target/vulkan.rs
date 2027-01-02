//! Vulkan 1.1 compute runtime with zero external Rust crate dependencies.
//!
//! Dynamically loads `libvulkan.so.1` on Linux (`dlopen`) or `vulkan-1.dll` on
//! Windows (`LoadLibraryA`). On macOS or any machine without a Vulkan loader or
//! ICD, [`VulkanContext::new`] returns `None` so callers fall back cleanly to
//! CPU execution.

use std::cell::RefCell;
use std::collections::HashMap;
use std::ffi::{c_char, c_void};
use std::ptr;

use super::spirv::{CompiledGraphicsPipeline, CompiledKernel, ShaderType};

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
type VkImage = u64;
type VkImageView = u64;
type VkRenderPass = u64;
type VkFramebuffer = u64;
type VkSurfaceKHR = u64;
type VkSwapchainKHR = u64;
type VkSemaphore = u64;
type VkFence = u64;

// Vulkan constants.
const VK_SUCCESS: VkResult = 0;
const VK_SUBOPTIMAL_KHR: VkResult = 1_000_001_003;
const VK_API_VERSION_1_1: u32 = (1 << 22) | (1 << 12);
const VK_FORMAT_B8G8R8A8_UNORM: u32 = 44;
const VK_COLOR_SPACE_SRGB_NONLINEAR_KHR: u32 = 0;
const VK_PRESENT_MODE_FIFO_KHR: u32 = 2;
const VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR: u32 = 0x1;
const VK_COMPOSITE_ALPHA_PRE_MULTIPLIED_BIT_KHR: u32 = 0x2;
const VK_COMPOSITE_ALPHA_POST_MULTIPLIED_BIT_KHR: u32 = 0x4;
const VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR: u32 = 0x8;
const VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR: u32 = 0x1;
const VK_IMAGE_LAYOUT_PRESENT_SRC_KHR: u32 = 1_000_001_002;
const VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT: u32 = 0x0000_0400;
const VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT: u32 = 0x0000_0100;
const VK_FENCE_CREATE_SIGNALED_BIT: u32 = 0x1;
const VK_STRUCTURE_TYPE_FENCE_CREATE_INFO: u32 = 8;
const VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO: u32 = 9;
const VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR: u32 = 1_000_001_000;
const VK_STRUCTURE_TYPE_PRESENT_INFO_KHR: u32 = 1_000_001_001;
const VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR: u32 = 1_000_009_000;
const VK_QUEUE_GRAPHICS_BIT: u32 = 0x1;
const VK_QUEUE_COMPUTE_BIT: u32 = 0x2;
const VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT: u32 = 0x2;
const VK_MEMORY_PROPERTY_HOST_COHERENT_BIT: u32 = 0x4;
const VK_BUFFER_USAGE_TRANSFER_DST_BIT: u32 = 0x2;
const VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT: u32 = 0x10;
const VK_BUFFER_USAGE_STORAGE_BUFFER_BIT: u32 = 0x20;
const VK_BUFFER_USAGE_VERTEX_BUFFER_BIT: u32 = 0x80;
const VK_SHARING_MODE_EXCLUSIVE: u32 = 0;
const VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER: u32 = 6;
const VK_DESCRIPTOR_TYPE_STORAGE_BUFFER: u32 = 7;
const VK_SHADER_STAGE_VERTEX_BIT: u32 = 0x1;
const VK_SHADER_STAGE_FRAGMENT_BIT: u32 = 0x10;
const VK_SHADER_STAGE_COMPUTE_BIT: u32 = 0x20;
const VK_PIPELINE_BIND_POINT_GRAPHICS: u32 = 0;
const VK_PIPELINE_BIND_POINT_COMPUTE: u32 = 1;
const VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT: u32 = 0x2;
const VK_COMMAND_BUFFER_LEVEL_PRIMARY: u32 = 0;
const VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT: u32 = 0x1;
const VK_WHOLE_SIZE: VkDeviceSize = u64::MAX;
const VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT: u32 = 0x0000_0800;
const VK_PIPELINE_STAGE_TRANSFER_BIT: u32 = 0x0000_1000;
const VK_PIPELINE_STAGE_HOST_BIT: u32 = 0x0000_4000;
const VK_ACCESS_SHADER_READ_BIT: u32 = 0x0000_0020;
const VK_ACCESS_SHADER_WRITE_BIT: u32 = 0x0000_0040;
const VK_ACCESS_TRANSFER_WRITE_BIT: u32 = 0x0000_1000;
const VK_ACCESS_HOST_READ_BIT: u32 = 0x0000_2000;
const VK_FORMAT_R8G8B8A8_UNORM: u32 = 37;
const VK_FORMAT_R32_UINT: u32 = 98;
const VK_FORMAT_R32_SINT: u32 = 99;
const VK_FORMAT_R32_SFLOAT: u32 = 100;
const VK_FORMAT_R32G32_SFLOAT: u32 = 103;
const VK_FORMAT_R32G32B32_SFLOAT: u32 = 106;
const VK_FORMAT_R32G32B32A32_SFLOAT: u32 = 109;
const VK_IMAGE_TYPE_2D: u32 = 1;
const VK_IMAGE_TILING_OPTIMAL: u32 = 0;
const VK_IMAGE_USAGE_TRANSFER_SRC_BIT: u32 = 0x1;
const VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT: u32 = 0x10;
const VK_IMAGE_LAYOUT_UNDEFINED: u32 = 0;
const VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL: u32 = 2;
const VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL: u32 = 6;
const VK_IMAGE_VIEW_TYPE_2D: u32 = 1;
const VK_IMAGE_ASPECT_COLOR_BIT: u32 = 0x1;
const VK_SAMPLE_COUNT_1_BIT: u32 = 0x1;
const VK_ATTACHMENT_LOAD_OP_CLEAR: u32 = 1;
const VK_ATTACHMENT_LOAD_OP_DONT_CARE: u32 = 2;
const VK_ATTACHMENT_STORE_OP_STORE: u32 = 0;
const VK_ATTACHMENT_STORE_OP_DONT_CARE: u32 = 1;
const VK_VERTEX_INPUT_RATE_VERTEX: u32 = 0;
const VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST: u32 = 3;
const VK_POLYGON_MODE_FILL: u32 = 0;
const VK_CULL_MODE_NONE: u32 = 0;
const VK_FRONT_FACE_COUNTER_CLOCKWISE: u32 = 0;
const VK_COLOR_COMPONENT_RGBA_BITS: u32 = 0xF;
const VK_SUBPASS_CONTENTS_INLINE: u32 = 0;

// Structure type constants.
const VK_STRUCTURE_TYPE_APPLICATION_INFO: u32 = 0;
const VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO: u32 = 1;
const VK_STRUCTURE_TYPE_DEVICE_QUEUE_CREATE_INFO: u32 = 2;
const VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO: u32 = 3;
const VK_STRUCTURE_TYPE_SUBMIT_INFO: u32 = 4;
const VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO: u32 = 5;
const VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO: u32 = 12;
const VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO: u32 = 14;
const VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO: u32 = 15;
const VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO: u32 = 16;
const VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO: u32 = 18;
const VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO: u32 = 19;
const VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO: u32 = 20;
const VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO: u32 = 22;
const VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO: u32 = 23;
const VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO: u32 = 24;
const VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO: u32 = 26;
const VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO: u32 = 28;
const VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO: u32 = 29;
const VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO: u32 = 30;
const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO: u32 = 32;
const VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO: u32 = 33;
const VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO: u32 = 34;
const VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET: u32 = 35;
const VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO: u32 = 37;
const VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO: u32 = 38;
const VK_STRUCTURE_TYPE_COMMAND_POOL_CREATE_INFO: u32 = 39;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO: u32 = 40;
const VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO: u32 = 42;
const VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO: u32 = 43;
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

const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2: u32 = 1_000_059_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES: u32 = 1_000_082_000;
const VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES: u32 = 1_000_083_000;

#[repr(C)]
#[derive(Clone, Copy)]
struct VkExtensionProperties {
    extension_name: [c_char; 256],
    spec_version: u32,
}

impl Default for VkExtensionProperties {
    fn default() -> Self {
        Self {
            extension_name: [0; 256],
            spec_version: 0,
        }
    }
}

#[repr(C)]
struct VkPhysicalDevice16BitStorageFeatures {
    s_type: u32,
    p_next: *mut c_void,
    storage_buffer_16bit_access: VkBool32,
    uniform_and_storage_buffer_16bit_access: VkBool32,
    storage_push_constant_16: VkBool32,
    storage_input_output_16: VkBool32,
}

#[repr(C)]
struct VkPhysicalDeviceShaderFloat16Int8Features {
    s_type: u32,
    p_next: *mut c_void,
    shader_float16: VkBool32,
    shader_int8: VkBool32,
}

#[repr(C)]
struct VkPhysicalDeviceFeatures2 {
    s_type: u32,
    p_next: *mut c_void,
    features: VkPhysicalDeviceFeatures,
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

// Vulkan 1.1 graphics structs for headless offscreen rendering.
#[repr(C)]
#[derive(Clone, Copy)]
struct VkExtent3D {
    width: u32,
    height: u32,
    depth: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkExtent2D {
    width: u32,
    height: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkOffset2D {
    x: i32,
    y: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkOffset3D {
    x: i32,
    y: i32,
    z: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkRect2D {
    offset: VkOffset2D,
    extent: VkExtent2D,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkViewport {
    x: f32,
    y: f32,
    width: f32,
    height: f32,
    min_depth: f32,
    max_depth: f32,
}

#[repr(C)]
struct VkImageCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    image_type: u32,
    format: u32,
    extent: VkExtent3D,
    mip_levels: u32,
    array_layers: u32,
    samples: u32,
    tiling: u32,
    usage: u32,
    sharing_mode: u32,
    queue_family_index_count: u32,
    p_queue_family_indices: *const u32,
    initial_layout: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkComponentMapping {
    r: u32,
    g: u32,
    b: u32,
    a: u32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkImageSubresourceRange {
    aspect_mask: u32,
    base_mip_level: u32,
    level_count: u32,
    base_array_layer: u32,
    layer_count: u32,
}

#[repr(C)]
struct VkImageViewCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    image: VkImage,
    view_type: u32,
    format: u32,
    components: VkComponentMapping,
    subresource_range: VkImageSubresourceRange,
}

#[repr(C)]
struct VkAttachmentDescription {
    flags: u32,
    format: u32,
    samples: u32,
    load_op: u32,
    store_op: u32,
    stencil_load_op: u32,
    stencil_store_op: u32,
    initial_layout: u32,
    final_layout: u32,
}

#[repr(C)]
struct VkAttachmentReference {
    attachment: u32,
    layout: u32,
}

#[repr(C)]
struct VkSubpassDescription {
    flags: u32,
    pipeline_bind_point: u32,
    input_attachment_count: u32,
    p_input_attachments: *const VkAttachmentReference,
    color_attachment_count: u32,
    p_color_attachments: *const VkAttachmentReference,
    p_resolve_attachments: *const VkAttachmentReference,
    p_depth_stencil_attachment: *const VkAttachmentReference,
    preserve_attachment_count: u32,
    p_preserve_attachments: *const u32,
}

#[repr(C)]
struct VkSubpassDependency {
    src_subpass: u32,
    dst_subpass: u32,
    src_stage_mask: u32,
    dst_stage_mask: u32,
    src_access_mask: u32,
    dst_access_mask: u32,
    dependency_flags: u32,
}

#[repr(C)]
struct VkRenderPassCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    attachment_count: u32,
    p_attachments: *const VkAttachmentDescription,
    subpass_count: u32,
    p_subpasses: *const VkSubpassDescription,
    dependency_count: u32,
    p_dependencies: *const VkSubpassDependency,
}

#[repr(C)]
struct VkFramebufferCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    render_pass: VkRenderPass,
    attachment_count: u32,
    p_attachments: *const VkImageView,
    width: u32,
    height: u32,
    layers: u32,
}

#[repr(C)]
struct VkVertexInputBindingDescription {
    binding: u32,
    stride: u32,
    input_rate: u32,
}

#[repr(C)]
struct VkVertexInputAttributeDescription {
    location: u32,
    binding: u32,
    format: u32,
    offset: u32,
}

#[repr(C)]
struct VkPipelineVertexInputStateCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    vertex_binding_description_count: u32,
    p_vertex_binding_descriptions: *const VkVertexInputBindingDescription,
    vertex_attribute_description_count: u32,
    p_vertex_attribute_descriptions: *const VkVertexInputAttributeDescription,
}

#[repr(C)]
struct VkPipelineInputAssemblyStateCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    topology: u32,
    primitive_restart_enable: VkBool32,
}

#[repr(C)]
struct VkPipelineViewportStateCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    viewport_count: u32,
    p_viewports: *const VkViewport,
    scissor_count: u32,
    p_scissors: *const VkRect2D,
}

#[repr(C)]
struct VkPipelineRasterizationStateCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    depth_clamp_enable: VkBool32,
    rasterizer_discard_enable: VkBool32,
    polygon_mode: u32,
    cull_mode: u32,
    front_face: u32,
    depth_bias_enable: VkBool32,
    depth_bias_constant_factor: f32,
    depth_bias_clamp: f32,
    depth_bias_slope_factor: f32,
    line_width: f32,
}

#[repr(C)]
struct VkPipelineMultisampleStateCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    rasterization_samples: u32,
    sample_shading_enable: VkBool32,
    min_sample_shading: f32,
    p_sample_mask: *const u32,
    alpha_to_coverage_enable: VkBool32,
    alpha_to_one_enable: VkBool32,
}

#[repr(C)]
struct VkPipelineColorBlendAttachmentState {
    blend_enable: VkBool32,
    src_color_blend_factor: u32,
    dst_color_blend_factor: u32,
    color_blend_op: u32,
    src_alpha_blend_factor: u32,
    dst_alpha_blend_factor: u32,
    alpha_blend_op: u32,
    color_write_mask: u32,
}

#[repr(C)]
struct VkPipelineColorBlendStateCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    logic_op_enable: VkBool32,
    logic_op: u32,
    attachment_count: u32,
    p_attachments: *const VkPipelineColorBlendAttachmentState,
    blend_constants: [f32; 4],
}

#[repr(C)]
struct VkGraphicsPipelineCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    stage_count: u32,
    p_stages: *const VkPipelineShaderStageCreateInfo,
    p_vertex_input_state: *const VkPipelineVertexInputStateCreateInfo,
    p_input_assembly_state: *const VkPipelineInputAssemblyStateCreateInfo,
    p_tessellation_state: *const c_void,
    p_viewport_state: *const VkPipelineViewportStateCreateInfo,
    p_rasterization_state: *const VkPipelineRasterizationStateCreateInfo,
    p_multisample_state: *const VkPipelineMultisampleStateCreateInfo,
    p_depth_stencil_state: *const c_void,
    p_color_blend_state: *const VkPipelineColorBlendStateCreateInfo,
    p_dynamic_state: *const c_void,
    layout: VkPipelineLayout,
    render_pass: VkRenderPass,
    subpass: u32,
    base_pipeline_handle: VkPipeline,
    base_pipeline_index: i32,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkClearValue {
    color_float32: [f32; 4],
}

#[repr(C)]
struct VkRenderPassBeginInfo {
    s_type: u32,
    p_next: *const c_void,
    render_pass: VkRenderPass,
    framebuffer: VkFramebuffer,
    render_area: VkRect2D,
    clear_value_count: u32,
    p_clear_values: *const VkClearValue,
}

#[repr(C)]
#[derive(Clone, Copy)]
struct VkImageSubresourceLayers {
    aspect_mask: u32,
    mip_level: u32,
    base_array_layer: u32,
    layer_count: u32,
}

#[repr(C)]
struct VkBufferImageCopy {
    buffer_offset: VkDeviceSize,
    buffer_row_length: u32,
    buffer_image_height: u32,
    image_subresource: VkImageSubresourceLayers,
    image_offset: VkOffset3D,
    image_extent: VkExtent3D,
}

type PfnCreateImage = unsafe extern "system" fn(
    VkDevice,
    *const VkImageCreateInfo,
    *const c_void,
    *mut VkImage,
) -> VkResult;
type PfnDestroyImage = unsafe extern "system" fn(VkDevice, VkImage, *const c_void);
type PfnGetImageMemoryRequirements =
    unsafe extern "system" fn(VkDevice, VkImage, *mut VkMemoryRequirements);
type PfnBindImageMemory =
    unsafe extern "system" fn(VkDevice, VkImage, VkDeviceMemory, VkDeviceSize) -> VkResult;
type PfnCreateImageView = unsafe extern "system" fn(
    VkDevice,
    *const VkImageViewCreateInfo,
    *const c_void,
    *mut VkImageView,
) -> VkResult;
type PfnDestroyImageView = unsafe extern "system" fn(VkDevice, VkImageView, *const c_void);
type PfnCreateRenderPass = unsafe extern "system" fn(
    VkDevice,
    *const VkRenderPassCreateInfo,
    *const c_void,
    *mut VkRenderPass,
) -> VkResult;
type PfnDestroyRenderPass = unsafe extern "system" fn(VkDevice, VkRenderPass, *const c_void);
type PfnCreateFramebuffer = unsafe extern "system" fn(
    VkDevice,
    *const VkFramebufferCreateInfo,
    *const c_void,
    *mut VkFramebuffer,
) -> VkResult;
type PfnDestroyFramebuffer = unsafe extern "system" fn(VkDevice, VkFramebuffer, *const c_void);
type PfnCreateGraphicsPipelines = unsafe extern "system" fn(
    VkDevice,
    u64,
    u32,
    *const VkGraphicsPipelineCreateInfo,
    *const c_void,
    *mut VkPipeline,
) -> VkResult;
type PfnCmdBeginRenderPass =
    unsafe extern "system" fn(VkCommandBuffer, *const VkRenderPassBeginInfo, u32);
type PfnCmdEndRenderPass = unsafe extern "system" fn(VkCommandBuffer);
type PfnCmdBindVertexBuffers =
    unsafe extern "system" fn(VkCommandBuffer, u32, u32, *const VkBuffer, *const VkDeviceSize);
type PfnCmdDraw = unsafe extern "system" fn(VkCommandBuffer, u32, u32, u32, u32);
type PfnCmdCopyImageToBuffer = unsafe extern "system" fn(
    VkCommandBuffer,
    VkImage,
    u32,
    VkBuffer,
    u32,
    *const VkBufferImageCopy,
);
type PfnCmdCopyBufferToImage = unsafe extern "system" fn(
    VkCommandBuffer,
    VkBuffer,
    VkImage,
    u32,
    u32,
    *const VkBufferImageCopy,
);

type VkSampler = u64;

const VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO: u32 = 31;
const VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER: u32 = 45;
const VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER: u32 = 1;
const VK_DESCRIPTOR_TYPE_STORAGE_IMAGE: u32 = 3;
const VK_IMAGE_USAGE_TRANSFER_DST_BIT: u32 = 0x0000_0002;
const VK_IMAGE_USAGE_SAMPLED_BIT: u32 = 0x0000_0004;
const VK_IMAGE_USAGE_STORAGE_BIT: u32 = 0x0000_0008;
const VK_IMAGE_LAYOUT_GENERAL: u32 = 1;
const VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL: u32 = 5;
const VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL: u32 = 7;
const VK_BUFFER_USAGE_TRANSFER_SRC_BIT: u32 = 0x1;
const VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT: u32 = 0x0000_0001;
const VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT: u32 = 0x0000_0080;
const VK_FILTER_NEAREST: u32 = 0;
const VK_SAMPLER_MIPMAP_MODE_NEAREST: u32 = 0;
const VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE: u32 = 2;
const VK_QUEUE_FAMILY_IGNORED: u32 = u32::MAX;

#[repr(C)]
struct VkSamplerCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    mag_filter: u32,
    min_filter: u32,
    mipmap_mode: u32,
    address_mode_u: u32,
    address_mode_v: u32,
    address_mode_w: u32,
    mip_lod_bias: f32,
    anisotropy_enable: VkBool32,
    max_anisotropy: f32,
    compare_enable: VkBool32,
    compare_op: u32,
    min_lod: f32,
    max_lod: f32,
    border_color: u32,
    unnormalized_coordinates: VkBool32,
}

#[repr(C)]
struct VkDescriptorImageInfo {
    sampler: VkSampler,
    image_view: VkImageView,
    image_layout: u32,
}

#[repr(C)]
struct VkImageMemoryBarrier {
    s_type: u32,
    p_next: *const c_void,
    src_access_mask: u32,
    dst_access_mask: u32,
    old_layout: u32,
    new_layout: u32,
    src_queue_family_index: u32,
    dst_queue_family_index: u32,
    image: VkImage,
    subresource_range: VkImageSubresourceRange,
}

type PfnCreateSampler = unsafe extern "system" fn(
    VkDevice,
    *const VkSamplerCreateInfo,
    *const c_void,
    *mut VkSampler,
) -> VkResult;
type PfnDestroySampler = unsafe extern "system" fn(VkDevice, VkSampler, *const c_void);

struct GraphicsFns {
    create_image: PfnCreateImage,
    destroy_image: PfnDestroyImage,
    get_image_memory_requirements: PfnGetImageMemoryRequirements,
    bind_image_memory: PfnBindImageMemory,
    create_image_view: PfnCreateImageView,
    destroy_image_view: PfnDestroyImageView,
    create_render_pass: PfnCreateRenderPass,
    destroy_render_pass: PfnDestroyRenderPass,
    create_framebuffer: PfnCreateFramebuffer,
    destroy_framebuffer: PfnDestroyFramebuffer,
    create_graphics_pipelines: PfnCreateGraphicsPipelines,
    cmd_begin_render_pass: PfnCmdBeginRenderPass,
    cmd_end_render_pass: PfnCmdEndRenderPass,
    cmd_bind_vertex_buffers: PfnCmdBindVertexBuffers,
    cmd_draw: PfnCmdDraw,
    cmd_copy_image_to_buffer: PfnCmdCopyImageToBuffer,
    cmd_copy_buffer_to_image: PfnCmdCopyBufferToImage,
    create_sampler: PfnCreateSampler,
    destroy_sampler: PfnDestroySampler,
}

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
    alloc_len: usize,
    usage: u32,
}

impl VulkanBuffer {
    /// Logical size of the buffer in bytes.
    pub fn byte_len(&self) -> usize {
        self.size
    }
}

struct PooledVkBuffer {
    buffer: VkBuffer,
    memory: VkDeviceMemory,
    alloc_len: usize,
    usage: u32,
}

const VK_POOL_MIN_CLASS: usize = 256;
const VK_POOL_DEFAULT_CAP: usize = 128;
const VK_POOL_DEFAULT_MAX_BYTES: usize = 256 * 1024 * 1024;

fn vulkan_size_class(size: usize) -> usize {
    size.max(VK_POOL_MIN_CLASS)
        .checked_next_power_of_two()
        .unwrap_or(size)
}

struct VulkanBufferPool {
    ready: Vec<PooledVkBuffer>,
    ready_bytes: usize,
    max_entries: usize,
    max_bytes: usize,
    driver_allocs: usize,
    pool_hits: usize,
}

impl Default for VulkanBufferPool {
    fn default() -> Self {
        Self {
            ready: Vec::new(),
            ready_bytes: 0,
            max_entries: VK_POOL_DEFAULT_CAP,
            max_bytes: VK_POOL_DEFAULT_MAX_BYTES,
            driver_allocs: 0,
            pool_hits: 0,
        }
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

#[repr(C)]
struct VkWin32SurfaceCreateInfoKHR {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    hinstance: *mut c_void,
    hwnd: *mut c_void,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkSurfaceCapabilitiesKHR {
    min_image_count: u32,
    max_image_count: u32,
    current_extent: VkExtent2D,
    min_image_extent: VkExtent2D,
    max_image_extent: VkExtent2D,
    max_image_array_layers: u32,
    supported_transforms: u32,
    current_transform: u32,
    supported_composite_alpha: u32,
    supported_usage_flags: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct VkSurfaceFormatKHR {
    format: u32,
    color_space: u32,
}

#[repr(C)]
struct VkSwapchainCreateInfoKHR {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
    surface: VkSurfaceKHR,
    min_image_count: u32,
    image_format: u32,
    image_color_space: u32,
    image_extent: VkExtent2D,
    image_array_layers: u32,
    image_usage: u32,
    image_sharing_mode: u32,
    queue_family_index_count: u32,
    p_queue_family_indices: *const u32,
    pre_transform: u32,
    composite_alpha: u32,
    present_mode: u32,
    clipped: VkBool32,
    old_swapchain: VkSwapchainKHR,
}

#[repr(C)]
struct VkPresentInfoKHR {
    s_type: u32,
    p_next: *const c_void,
    wait_semaphore_count: u32,
    p_wait_semaphores: *const VkSemaphore,
    swapchain_count: u32,
    p_swapchains: *const VkSwapchainKHR,
    p_image_indices: *const u32,
    p_results: *mut VkResult,
}

#[repr(C)]
struct VkSemaphoreCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
}

#[repr(C)]
struct VkFenceCreateInfo {
    s_type: u32,
    p_next: *const c_void,
    flags: u32,
}

type PfnCreateWin32SurfaceKHR = unsafe extern "system" fn(
    VkInstance,
    *const VkWin32SurfaceCreateInfoKHR,
    *const c_void,
    *mut VkSurfaceKHR,
) -> VkResult;
type PfnDestroySurfaceKHR = unsafe extern "system" fn(VkInstance, VkSurfaceKHR, *const c_void);
type PfnGetPhysicalDeviceSurfaceSupportKHR =
    unsafe extern "system" fn(VkPhysicalDevice, u32, VkSurfaceKHR, *mut VkBool32) -> VkResult;
type PfnGetPhysicalDeviceSurfaceCapabilitiesKHR = unsafe extern "system" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut VkSurfaceCapabilitiesKHR,
) -> VkResult;
type PfnGetPhysicalDeviceSurfaceFormatsKHR = unsafe extern "system" fn(
    VkPhysicalDevice,
    VkSurfaceKHR,
    *mut u32,
    *mut VkSurfaceFormatKHR,
) -> VkResult;
type PfnCreateSwapchainKHR = unsafe extern "system" fn(
    VkDevice,
    *const VkSwapchainCreateInfoKHR,
    *const c_void,
    *mut VkSwapchainKHR,
) -> VkResult;
type PfnDestroySwapchainKHR = unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *const c_void);
type PfnGetSwapchainImagesKHR =
    unsafe extern "system" fn(VkDevice, VkSwapchainKHR, *mut u32, *mut VkImage) -> VkResult;
type PfnAcquireNextImageKHR = unsafe extern "system" fn(
    VkDevice,
    VkSwapchainKHR,
    u64,
    VkSemaphore,
    VkFence,
    *mut u32,
) -> VkResult;
type PfnQueuePresentKHR = unsafe extern "system" fn(VkQueue, *const VkPresentInfoKHR) -> VkResult;
type PfnCreateSemaphore = unsafe extern "system" fn(
    VkDevice,
    *const VkSemaphoreCreateInfo,
    *const c_void,
    *mut VkSemaphore,
) -> VkResult;
type PfnDestroySemaphore = unsafe extern "system" fn(VkDevice, VkSemaphore, *const c_void);
type PfnCreateFence = unsafe extern "system" fn(
    VkDevice,
    *const VkFenceCreateInfo,
    *const c_void,
    *mut VkFence,
) -> VkResult;
type PfnDestroyFence = unsafe extern "system" fn(VkDevice, VkFence, *const c_void);
type PfnWaitForFences =
    unsafe extern "system" fn(VkDevice, u32, *const VkFence, VkBool32, u64) -> VkResult;
type PfnResetFences = unsafe extern "system" fn(VkDevice, u32, *const VkFence) -> VkResult;
type PfnDeviceWaitIdle = unsafe extern "system" fn(VkDevice) -> VkResult;

struct WsiFns {
    create_win32_surface: Option<PfnCreateWin32SurfaceKHR>,
    destroy_surface: PfnDestroySurfaceKHR,
    get_surface_support: PfnGetPhysicalDeviceSurfaceSupportKHR,
    get_surface_capabilities: PfnGetPhysicalDeviceSurfaceCapabilitiesKHR,
    get_surface_formats: PfnGetPhysicalDeviceSurfaceFormatsKHR,
    create_swapchain: PfnCreateSwapchainKHR,
    destroy_swapchain: PfnDestroySwapchainKHR,
    get_swapchain_images: PfnGetSwapchainImagesKHR,
    acquire_next_image: PfnAcquireNextImageKHR,
    queue_present: PfnQueuePresentKHR,
    create_semaphore: PfnCreateSemaphore,
    destroy_semaphore: PfnDestroySemaphore,
    create_fence: PfnCreateFence,
    destroy_fence: PfnDestroyFence,
    wait_for_fences: PfnWaitForFences,
    reset_fences: PfnResetFences,
    device_wait_idle: PfnDeviceWaitIdle,
}

/// A live Vulkan WSI swapchain bound to a native OS window surface.
/// Destroyed cleanly via [`VulkanContext::destroy_swapchain`] before closing
/// the owning native window.
pub struct VulkanSwapchain {
    surface: VkSurfaceKHR,
    swapchain: VkSwapchainKHR,
    format: u32,
    width: u32,
    height: u32,
    render_pass: VkRenderPass,
    image_views: Vec<VkImageView>,
    framebuffers: Vec<VkFramebuffer>,
    image_available: VkSemaphore,
    render_finished: VkSemaphore,
    in_flight_fence: VkFence,
}

impl VulkanSwapchain {
    /// Width of the swapchain images in pixels.
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height of the swapchain images in pixels.
    pub fn height(&self) -> u32 {
        self.height
    }
}

/// Descriptor set layout category for a Vulkan graphics pipeline.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum VulkanPipelineDescKind {
    None,
    Uniform,
    Texture,
}

/// Cache key for a compiled Vulkan graphics pipeline (`VkPipeline` +
/// `VkPipelineLayout` + optional `VkDescriptorSetLayout`).
///
/// Includes every input that affects the compiled pipeline: vertex & fragment
/// SPIR-V words, vertex buffer stride, vertex attribute `(location, format,
/// offset)` descriptors, descriptor binding layout kind, render-pass color
/// attachment format, and static viewport/scissor dimensions.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct VulkanGraphicsPipelineKey {
    vertex_words: Vec<u32>,
    fragment_words: Vec<u32>,
    vertex_stride: u32,
    vertex_attrs: Vec<(u32, u32, u32)>,
    desc_kind: VulkanPipelineDescKind,
    color_format: u32,
    width: u32,
    height: u32,
}

impl VulkanGraphicsPipelineKey {
    /// Builds a cache key for a compiled SPIR-V mesh graphics pipeline.
    pub fn from_mesh_pipeline(
        pipeline: &CompiledGraphicsPipeline,
        color_format: u32,
        width: u32,
        height: u32,
    ) -> Self {
        let spec = &pipeline.spec;
        Self {
            vertex_words: pipeline.vertex_words.clone(),
            fragment_words: pipeline.fragment_words.clone(),
            vertex_stride: spec.vertex_stride,
            vertex_attrs: spec
                .vertex_fields
                .iter()
                .map(|f| (f.location, shader_type_vk_format(f.ty), f.offset))
                .collect(),
            desc_kind: if spec.uniform_fields.is_empty() {
                VulkanPipelineDescKind::None
            } else {
                VulkanPipelineDescKind::Uniform
            },
            color_format,
            width,
            height,
        }
    }

    /// Builds a cache key for the built-in 2-triangle textured quad pipeline.
    pub fn for_textured_quad(color_format: u32, width: u32, height: u32) -> Self {
        let (vertex_words, fragment_words) = textured_quad_spirv();
        Self {
            vertex_words,
            fragment_words,
            vertex_stride: 16,
            vertex_attrs: vec![
                (0, VK_FORMAT_R32G32_SFLOAT, 0),
                (1, VK_FORMAT_R32G32_SFLOAT, 8),
            ],
            desc_kind: VulkanPipelineDescKind::Texture,
            color_format,
            width,
            height,
        }
    }
}

#[derive(Clone, Copy)]
struct CachedVulkanGraphicsPipeline {
    desc_layout: VkDescriptorSetLayout,
    pipe_layout: VkPipelineLayout,
    pipeline: VkPipeline,
}

/// Live Vulkan 1.1+ compute context.
pub struct VulkanContext {
    _lib: loader::Lib,
    instance: VkInstance,
    physical_device: VkPhysicalDevice,
    queue_family_index: u32,
    device: VkDevice,
    queue: VkQueue,
    command_pool: VkCommandPool,
    mem_props: VkPhysicalDeviceMemoryProperties,
    supports_f16: bool,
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
    graphics: Option<GraphicsFns>,
    wsi: Option<WsiFns>,
    graphics_pipelines: HashMap<VulkanGraphicsPipelineKey, CachedVulkanGraphicsPipeline>,
    blit_rgb_pipeline: Option<VulkanPipeline>,
    render_pipeline_compiles: usize,
    buffer_pool: RefCell<VulkanBufferPool>,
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
        Self::new_with_wsi(false)
    }

    /// Attempts to initialize a Vulkan 1.1 device with WSI surface and
    /// `VK_KHR_swapchain` presentation extensions enabled (`VK_KHR_surface` +
    /// `VK_KHR_win32_surface` on Windows).
    pub fn new_for_presentation() -> Option<Self> {
        Self::new_with_wsi(true)
    }

    fn new_with_wsi(enable_wsi: bool) -> Option<Self> {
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
        let wsi_exts: [*const c_char; 2] =
            [c"VK_KHR_surface".as_ptr(), c"VK_KHR_win32_surface".as_ptr()];
        let inst_info = VkInstanceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_INSTANCE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            p_application_info: &app_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: if enable_wsi { wsi_exts.len() as u32 } else { 0 },
            pp_enabled_extension_names: if enable_wsi {
                wsi_exts.as_ptr()
            } else {
                ptr::null()
            },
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
        Self::init_device(lib, instance, get_inst_proc, destroy_instance, enable_wsi)
    }

    fn init_device(
        lib: loader::Lib,
        instance: VkInstance,
        get_inst_proc: PfnGetInstanceProcAddr,
        destroy_instance: PfnDestroyInstance,
        enable_wsi: bool,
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

        // Find a physical device with a graphics+compute queue family (preferred)
        // or a compute-only queue family as fallback.
        let mut chosen: Option<(VkPhysicalDevice, u32, bool)> = None;
        for phys in phys_devs {
            let mut q_count: u32 = 0;
            unsafe { get_qfam(phys, &mut q_count, ptr::null_mut()) };
            if q_count == 0 {
                continue;
            }
            let mut qfams = vec![VkQueueFamilyProperties::default(); q_count as usize];
            unsafe { get_qfam(phys, &mut q_count, qfams.as_mut_ptr()) };
            if let Some((idx, _)) = qfams.iter().enumerate().find(|(_, q)| {
                (q.queue_flags & (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT))
                    == (VK_QUEUE_GRAPHICS_BIT | VK_QUEUE_COMPUTE_BIT)
            }) {
                chosen = Some((phys, idx as u32, true));
                break;
            }
            if chosen.is_none()
                && let Some((idx, _)) = qfams
                    .iter()
                    .enumerate()
                    .find(|(_, q)| (q.queue_flags & VK_QUEUE_COMPUTE_BIT) != 0)
            {
                chosen = Some((phys, idx as u32, false));
            }
        }
        let (phys_dev, queue_family_index, has_graphics) = chosen?;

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

        // Probe optional 16-bit storage + shaderFloat16 support (Vulkan 1.1+).
        type PfnGetFeatures2 =
            unsafe extern "system" fn(VkPhysicalDevice, *mut VkPhysicalDeviceFeatures2);
        type PfnEnumDevExts = unsafe extern "system" fn(
            VkPhysicalDevice,
            *const c_char,
            *mut u32,
            *mut VkExtensionProperties,
        ) -> VkResult;
        let mut supports_f16 = false;
        let mut has_ext_16bit = false;
        let mut has_ext_f16 = false;
        let get_features2_raw =
            unsafe { get_inst_proc(instance, c"vkGetPhysicalDeviceFeatures2".as_ptr()) };
        let enum_exts_raw =
            unsafe { get_inst_proc(instance, c"vkEnumerateDeviceExtensionProperties".as_ptr()) };
        if let (Some(gf2_fn), Some(ee_fn)) = (get_features2_raw, enum_exts_raw) {
            let get_features2: PfnGetFeatures2 = unsafe { std::mem::transmute(gf2_fn) };
            let enum_exts: PfnEnumDevExts = unsafe { std::mem::transmute(ee_fn) };
            let mut ext_count: u32 = 0;
            if unsafe { enum_exts(phys_dev, ptr::null(), &mut ext_count, ptr::null_mut()) }
                == VK_SUCCESS
                && ext_count > 0
            {
                let mut exts = vec![VkExtensionProperties::default(); ext_count as usize];
                if unsafe { enum_exts(phys_dev, ptr::null(), &mut ext_count, exts.as_mut_ptr()) }
                    == VK_SUCCESS
                {
                    for ext in &exts {
                        let name = unsafe { std::ffi::CStr::from_ptr(ext.extension_name.as_ptr()) };
                        if name == c"VK_KHR_16bit_storage" {
                            has_ext_16bit = true;
                        } else if name == c"VK_KHR_shader_float16_int8" {
                            has_ext_f16 = true;
                        }
                    }
                }
            }
            if has_ext_16bit && has_ext_f16 {
                let mut f16_feats = VkPhysicalDeviceShaderFloat16Int8Features {
                    s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES,
                    p_next: ptr::null_mut(),
                    shader_float16: 0,
                    shader_int8: 0,
                };
                let mut storage16_feats = VkPhysicalDevice16BitStorageFeatures {
                    s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES,
                    p_next: (&mut f16_feats as *mut VkPhysicalDeviceShaderFloat16Int8Features)
                        .cast(),
                    storage_buffer_16bit_access: 0,
                    uniform_and_storage_buffer_16bit_access: 0,
                    storage_push_constant_16: 0,
                    storage_input_output_16: 0,
                };
                let mut feats2 = VkPhysicalDeviceFeatures2 {
                    s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_FEATURES_2,
                    p_next: (&mut storage16_feats as *mut VkPhysicalDevice16BitStorageFeatures)
                        .cast(),
                    features: VkPhysicalDeviceFeatures::default(),
                };
                unsafe { get_features2(phys_dev, &mut feats2) };
                supports_f16 = storage16_feats.storage_buffer_16bit_access != 0
                    && f16_feats.shader_float16 != 0;
            }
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
        let mut enabled_exts: Vec<*const c_char> = Vec::new();
        if enable_wsi {
            enabled_exts.push(c"VK_KHR_swapchain".as_ptr());
        }
        let mut enable_f16_feats = VkPhysicalDeviceShaderFloat16Int8Features {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_SHADER_FLOAT16_INT8_FEATURES,
            p_next: ptr::null_mut(),
            shader_float16: 1,
            shader_int8: 0,
        };
        let enable_storage16_feats = VkPhysicalDevice16BitStorageFeatures {
            s_type: VK_STRUCTURE_TYPE_PHYSICAL_DEVICE_16BIT_STORAGE_FEATURES,
            p_next: (&mut enable_f16_feats as *mut VkPhysicalDeviceShaderFloat16Int8Features)
                .cast(),
            storage_buffer_16bit_access: 1,
            uniform_and_storage_buffer_16bit_access: 0,
            storage_push_constant_16: 0,
            storage_input_output_16: 0,
        };
        if supports_f16 {
            enabled_exts.push(c"VK_KHR_16bit_storage".as_ptr());
            enabled_exts.push(c"VK_KHR_shader_float16_int8".as_ptr());
        }
        let dev_info = VkDeviceCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DEVICE_CREATE_INFO,
            p_next: if supports_f16 {
                (&enable_storage16_feats as *const VkPhysicalDevice16BitStorageFeatures).cast()
            } else {
                ptr::null()
            },
            flags: 0,
            queue_create_info_count: 1,
            p_queue_create_infos: &queue_info,
            enabled_layer_count: 0,
            pp_enabled_layer_names: ptr::null(),
            enabled_extension_count: enabled_exts.len() as u32,
            pp_enabled_extension_names: if enabled_exts.is_empty() {
                ptr::null()
            } else {
                enabled_exts.as_ptr()
            },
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

        let graphics = if has_graphics {
            (|| -> Option<GraphicsFns> {
                Some(GraphicsFns {
                    create_image: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateImage",
                        PfnCreateImage
                    ),
                    destroy_image: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroyImage",
                        PfnDestroyImage
                    ),
                    get_image_memory_requirements: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkGetImageMemoryRequirements",
                        PfnGetImageMemoryRequirements
                    ),
                    bind_image_memory: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkBindImageMemory",
                        PfnBindImageMemory
                    ),
                    create_image_view: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateImageView",
                        PfnCreateImageView
                    ),
                    destroy_image_view: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroyImageView",
                        PfnDestroyImageView
                    ),
                    create_render_pass: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateRenderPass",
                        PfnCreateRenderPass
                    ),
                    destroy_render_pass: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroyRenderPass",
                        PfnDestroyRenderPass
                    ),
                    create_framebuffer: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateFramebuffer",
                        PfnCreateFramebuffer
                    ),
                    destroy_framebuffer: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroyFramebuffer",
                        PfnDestroyFramebuffer
                    ),
                    create_graphics_pipelines: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateGraphicsPipelines",
                        PfnCreateGraphicsPipelines
                    ),
                    cmd_begin_render_pass: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCmdBeginRenderPass",
                        PfnCmdBeginRenderPass
                    ),
                    cmd_end_render_pass: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCmdEndRenderPass",
                        PfnCmdEndRenderPass
                    ),
                    cmd_bind_vertex_buffers: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCmdBindVertexBuffers",
                        PfnCmdBindVertexBuffers
                    ),
                    cmd_draw: load_dev_fn!(get_dev_proc, device, c"vkCmdDraw", PfnCmdDraw),
                    cmd_copy_image_to_buffer: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCmdCopyImageToBuffer",
                        PfnCmdCopyImageToBuffer
                    ),
                    cmd_copy_buffer_to_image: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCmdCopyBufferToImage",
                        PfnCmdCopyBufferToImage
                    ),
                    create_sampler: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateSampler",
                        PfnCreateSampler
                    ),
                    destroy_sampler: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroySampler",
                        PfnDestroySampler
                    ),
                })
            })()
        } else {
            None
        };

        let wsi = if enable_wsi && graphics.is_some() {
            (|| -> Option<WsiFns> {
                let create_win32_surface = unsafe {
                    get_inst_proc(instance, c"vkCreateWin32SurfaceKHR".as_ptr())
                        .map(|f| std::mem::transmute::<PfnVoid, PfnCreateWin32SurfaceKHR>(f))
                };
                Some(WsiFns {
                    create_win32_surface,
                    destroy_surface: load_inst_fn!(
                        get_inst_proc,
                        instance,
                        c"vkDestroySurfaceKHR",
                        PfnDestroySurfaceKHR
                    ),
                    get_surface_support: load_inst_fn!(
                        get_inst_proc,
                        instance,
                        c"vkGetPhysicalDeviceSurfaceSupportKHR",
                        PfnGetPhysicalDeviceSurfaceSupportKHR
                    ),
                    get_surface_capabilities: load_inst_fn!(
                        get_inst_proc,
                        instance,
                        c"vkGetPhysicalDeviceSurfaceCapabilitiesKHR",
                        PfnGetPhysicalDeviceSurfaceCapabilitiesKHR
                    ),
                    get_surface_formats: load_inst_fn!(
                        get_inst_proc,
                        instance,
                        c"vkGetPhysicalDeviceSurfaceFormatsKHR",
                        PfnGetPhysicalDeviceSurfaceFormatsKHR
                    ),
                    create_swapchain: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateSwapchainKHR",
                        PfnCreateSwapchainKHR
                    ),
                    destroy_swapchain: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroySwapchainKHR",
                        PfnDestroySwapchainKHR
                    ),
                    get_swapchain_images: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkGetSwapchainImagesKHR",
                        PfnGetSwapchainImagesKHR
                    ),
                    acquire_next_image: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkAcquireNextImageKHR",
                        PfnAcquireNextImageKHR
                    ),
                    queue_present: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkQueuePresentKHR",
                        PfnQueuePresentKHR
                    ),
                    create_semaphore: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateSemaphore",
                        PfnCreateSemaphore
                    ),
                    destroy_semaphore: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroySemaphore",
                        PfnDestroySemaphore
                    ),
                    create_fence: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkCreateFence",
                        PfnCreateFence
                    ),
                    destroy_fence: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDestroyFence",
                        PfnDestroyFence
                    ),
                    wait_for_fences: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkWaitForFences",
                        PfnWaitForFences
                    ),
                    reset_fences: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkResetFences",
                        PfnResetFences
                    ),
                    device_wait_idle: load_dev_fn!(
                        get_dev_proc,
                        device,
                        c"vkDeviceWaitIdle",
                        PfnDeviceWaitIdle
                    ),
                })
            })()
        } else {
            None
        };

        // All handles and function pointers are initialized; disarm cleanup guards.
        pool_guard.0 = None;
        dev_guard.0 = None;
        inst_guard.0 = None;

        Some(Self {
            _lib: lib,
            instance,
            physical_device: phys_dev,
            queue_family_index,
            device,
            queue,
            command_pool,
            mem_props,
            supports_f16,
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
            graphics,
            wsi,
            graphics_pipelines: HashMap::new(),
            blit_rgb_pipeline: None,
            render_pipeline_compiles: 0,
            buffer_pool: RefCell::new(VulkanBufferPool::default()),
        })
    }

    /// Total number of Vulkan graphics pipeline compilations (`vkCreateGraphicsPipelines`)
    /// performed by this context (excludes cache hits).
    pub fn render_pipeline_compiles(&self) -> usize {
        self.render_pipeline_compiles
    }

    /// Number of idle `VkBuffer`s currently held in the ready recycling pool.
    pub fn pooled_buffer_count(&self) -> usize {
        self.buffer_pool.borrow().ready.len()
    }

    /// Total bytes of idle `VkBuffer`s currently held in the ready recycling pool.
    pub fn pooled_bytes(&self) -> usize {
        self.buffer_pool.borrow().ready_bytes
    }

    /// Total number of Vulkan driver `vkCreateBuffer`/`vkAllocateMemory` allocations performed.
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
            unsafe {
                (self.destroy_buffer)(self.device, evicted.buffer, ptr::null());
                (self.free_memory)(self.device, evicted.memory, ptr::null());
            }
        }
    }

    /// Whether the Vulkan device supports WSI swapchain presentation.
    pub fn supports_presentation(&self) -> bool {
        self.wsi.is_some()
    }

    /// Whether the Vulkan device supports headless graphics rendering.
    pub fn supports_graphics(&self) -> bool {
        self.graphics.is_some()
    }

    /// Whether the Vulkan device supports `shaderFloat16` and 16-bit storage buffers.
    pub fn supports_f16(&self) -> bool {
        self.supports_f16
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

    /// Allocates a device storage buffer of `byte_len` bytes, reusing an idle
    /// size-class-matched buffer from the ready pool when available.
    pub fn alloc_buffer(&self, byte_len: usize) -> Result<VulkanBuffer, String> {
        self.alloc_buffer_usage(byte_len, VK_BUFFER_USAGE_STORAGE_BUFFER_BIT)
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

    /// Overwrites an existing host-visible `VulkanBuffer` in place without
    /// reallocating device memory.
    pub fn update_buffer(&mut self, buf: &VulkanBuffer, data: &[u8]) -> Result<(), String> {
        if data.len() != buf.size {
            return Err(format!(
                "buffer update byte length {} does not match buffer size {}",
                data.len(),
                buf.size
            ));
        }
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
                return Err(format!("vkMapMemory (update_buffer) failed: {res}"));
            }
            unsafe {
                ptr::copy_nonoverlapping(data.as_ptr(), mapped.cast::<u8>(), data.len());
                (self.unmap_memory)(self.device, buf.memory);
            }
        }
        self.stats.uploads += 1;
        Ok(())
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

    /// Recycles a device buffer into the bounded size-class LRU pool, evicting
    /// oldest entries via `vkDestroyBuffer` + `vkFreeMemory` when over budget.
    pub fn destroy_buffer(&self, buf: VulkanBuffer) {
        let mut pool = self.buffer_pool.borrow_mut();
        if buf.alloc_len > pool.max_bytes || pool.max_entries == 0 {
            unsafe {
                (self.destroy_buffer)(self.device, buf.buffer, ptr::null());
                (self.free_memory)(self.device, buf.memory, ptr::null());
            }
            return;
        }
        while !pool.ready.is_empty()
            && (pool.ready.len() >= pool.max_entries
                || pool.ready_bytes.saturating_add(buf.alloc_len) > pool.max_bytes)
        {
            let evicted = pool.ready.remove(0);
            pool.ready_bytes = pool.ready_bytes.saturating_sub(evicted.alloc_len);
            unsafe {
                (self.destroy_buffer)(self.device, evicted.buffer, ptr::null());
                (self.free_memory)(self.device, evicted.memory, ptr::null());
            }
        }
        pool.ready_bytes += buf.alloc_len;
        pool.ready.push(PooledVkBuffer {
            buffer: buf.buffer,
            memory: buf.memory,
            alloc_len: buf.alloc_len,
            usage: buf.usage,
        });
    }

    /// Compiles a SPIR-V 1.3 compute shader into a Vulkan compute pipeline.
    pub fn compile_pipeline(&self, kernel: &CompiledKernel) -> Result<VulkanPipeline, String> {
        if kernel.uses_f16() && !self.supports_f16 {
            return Err(
                "Vulkan device does not support shaderFloat16 / storageBuffer16BitAccess"
                    .to_string(),
            );
        }
        if kernel.uses_f64() && !self.supports_f64 {
            return Err("Vulkan device does not support shaderFloat64".to_string());
        }
        if kernel.uses_i64() && !self.supports_i64 {
            return Err("Vulkan device does not support shaderInt64".to_string());
        }
        self.compile_pipeline_raw(&kernel.words, kernel.binding_count())
    }

    /// Compiles raw SPIR-V 1.3 compute shader words with `binding_count`
    /// storage buffer bindings into a Vulkan compute pipeline.
    pub fn compile_pipeline_raw(
        &self,
        words: &[u32],
        binding_count: u32,
    ) -> Result<VulkanPipeline, String> {
        let sm_info = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: words.len() * 4,
            p_code: words.as_ptr(),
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
        let slices: Vec<(&VulkanBuffer, u64)> = buffers.iter().map(|&b| (b, 0)).collect();
        self.dispatch_with_offsets(pipeline, &slices, groups)
    }

    /// Dispatches `pipeline` binding each `(buffer, byte_offset)` pair at its
    /// descriptor binding index `0..buffers.len()`.
    ///
    /// Multiple bindings (including both inputs and output) may reference
    /// disjoint aligned byte ranges of a single pre-allocated workspace
    /// `VkBuffer` planned by `scalar::workspace::plan_workspace`.
    pub fn dispatch_with_offsets(
        &mut self,
        pipeline: &VulkanPipeline,
        buffers: &[(&VulkanBuffer, u64)],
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
            .map(|&(b, offset)| VkDescriptorBufferInfo {
                buffer: b.buffer,
                offset,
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

    fn alloc_buffer_usage(&self, size: usize, usage: u32) -> Result<VulkanBuffer, String> {
        let alloc_len = vulkan_size_class(size);
        {
            let mut pool = self.buffer_pool.borrow_mut();
            if let Some(pos) = pool
                .ready
                .iter()
                .rposition(|e| e.alloc_len == alloc_len && e.usage == usage)
            {
                let entry = pool.ready.remove(pos);
                pool.ready_bytes = pool.ready_bytes.saturating_sub(entry.alloc_len);
                pool.pool_hits += 1;
                return Ok(VulkanBuffer {
                    buffer: entry.buffer,
                    memory: entry.memory,
                    size,
                    alloc_len: entry.alloc_len,
                    usage: entry.usage,
                });
            }
        }
        let alloc_bytes = alloc_len as VkDeviceSize;
        let buf_info = VkBufferCreateInfo {
            s_type: VK_STRUCTURE_TYPE_BUFFER_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            size: alloc_bytes,
            usage,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
        };
        let mut buffer: VkBuffer = 0;
        let res = unsafe { (self.create_buffer)(self.device, &buf_info, ptr::null(), &mut buffer) };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateBuffer failed: {res}"));
        }

        let mut reqs = VkMemoryRequirements::default();
        unsafe { (self.get_buffer_memory_requirements)(self.device, buffer, &mut reqs) };
        let Some(mem_idx) = self.find_memory_type(
            reqs.memory_type_bits,
            VK_MEMORY_PROPERTY_HOST_VISIBLE_BIT | VK_MEMORY_PROPERTY_HOST_COHERENT_BIT,
        ) else {
            unsafe { (self.destroy_buffer)(self.device, buffer, ptr::null()) };
            return Err("no host-visible coherent Vulkan memory type found".to_string());
        };

        let alloc_info = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: reqs.size,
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

        self.buffer_pool.borrow_mut().driver_allocs += 1;
        Ok(VulkanBuffer {
            buffer,
            memory,
            size,
            alloc_len,
            usage,
        })
    }

    fn upload_with_usage(&self, data: &[u8], usage: u32) -> Result<VulkanBuffer, String> {
        let buf = self.alloc_buffer_usage(data.len(), usage)?;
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
            if res != VK_SUCCESS || mapped.is_null() {
                self.destroy_buffer(buf);
                return Err(format!("vkMapMemory failed: {res}"));
            }
            unsafe {
                ptr::copy_nonoverlapping(data.as_ptr(), mapped.cast::<u8>(), data.len());
                (self.unmap_memory)(self.device, buf.memory);
            }
        }
        Ok(buf)
    }

    /// Creates a persistent 2D RGBA8 Vulkan texture (`VkImage` + `VkImageView`)
    /// initialized with `rgba8` (`width * height * 4` bytes, top-to-bottom).
    pub fn create_texture_rgba8(
        &mut self,
        width: u32,
        height: u32,
        rgba8: &[u8],
    ) -> Result<VulkanTexture, String> {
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
        let Some(gfx) = self.graphics.as_ref() else {
            return Err("Vulkan device does not support graphics rendering".to_string());
        };
        let create_image = gfx.create_image;
        let destroy_image = gfx.destroy_image;
        let get_image_memory_requirements = gfx.get_image_memory_requirements;
        let bind_image_memory = gfx.bind_image_memory;
        let create_image_view = gfx.create_image_view;

        let img_info = VkImageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image_type: VK_IMAGE_TYPE_2D,
            format: VK_FORMAT_R8G8B8A8_UNORM,
            extent: VkExtent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: VK_SAMPLE_COUNT_1_BIT,
            tiling: VK_IMAGE_TILING_OPTIMAL,
            usage: VK_IMAGE_USAGE_TRANSFER_DST_BIT
                | VK_IMAGE_USAGE_SAMPLED_BIT
                | VK_IMAGE_USAGE_STORAGE_BIT,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
        };
        let mut image: VkImage = 0;
        let res = unsafe { create_image(self.device, &img_info, ptr::null(), &mut image) };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateImage (texture) failed: {res}"));
        }
        let mut reqs = VkMemoryRequirements::default();
        unsafe { get_image_memory_requirements(self.device, image, &mut reqs) };
        let Some(mem_idx) = self.find_memory_type(reqs.memory_type_bits, 0) else {
            unsafe { destroy_image(self.device, image, ptr::null()) };
            return Err("no compatible Vulkan memory type for 2D texture".to_string());
        };
        let alloc_info = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: reqs.size,
            memory_type_index: mem_idx,
        };
        let mut memory: VkDeviceMemory = 0;
        let res =
            unsafe { (self.allocate_memory)(self.device, &alloc_info, ptr::null(), &mut memory) };
        if res != VK_SUCCESS {
            unsafe { destroy_image(self.device, image, ptr::null()) };
            return Err(format!("vkAllocateMemory (texture) failed: {res}"));
        }
        let res = unsafe { bind_image_memory(self.device, image, memory, 0) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_memory)(self.device, memory, ptr::null());
                destroy_image(self.device, image, ptr::null());
            }
            return Err(format!("vkBindImageMemory (texture) failed: {res}"));
        }
        let view_info = VkImageViewCreateInfo {
            s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image,
            view_type: VK_IMAGE_VIEW_TYPE_2D,
            format: VK_FORMAT_R8G8B8A8_UNORM,
            components: VkComponentMapping::default(),
            subresource_range: VkImageSubresourceRange {
                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
        };
        let mut view: VkImageView = 0;
        let res = unsafe { create_image_view(self.device, &view_info, ptr::null(), &mut view) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_memory)(self.device, memory, ptr::null());
                destroy_image(self.device, image, ptr::null());
            }
            return Err(format!("vkCreateImageView (texture) failed: {res}"));
        }

        let mut tex = VulkanTexture {
            image,
            memory,
            view,
            width,
            height,
        };
        if let Err(e) = self.upload_texture_pixels(&mut tex, rgba8, VK_IMAGE_LAYOUT_UNDEFINED) {
            self.destroy_texture(tex);
            return Err(e);
        }
        Ok(tex)
    }

    /// Replaces the contents of an existing 2D RGBA8 Vulkan texture in place.
    pub fn update_texture_rgba8(
        &mut self,
        tex: &mut VulkanTexture,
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
        self.upload_texture_pixels(tex, rgba8, VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL)
    }

    fn ensure_blit_rgb_pipeline(
        &mut self,
    ) -> Result<(VkDescriptorSetLayout, VkPipelineLayout, VkPipeline), String> {
        if let Some(p) = self.blit_rgb_pipeline.as_ref() {
            return Ok((p.descriptor_set_layout, p.pipeline_layout, p.pipeline));
        }
        let words = blit_rgb_f32_to_rgba8_spirv();
        let sm_info = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: std::mem::size_of_val(words.as_slice()),
            p_code: words.as_ptr(),
        };
        let mut shader_module: VkShaderModule = 0;
        let res = unsafe {
            (self.create_shader_module)(self.device, &sm_info, ptr::null(), &mut shader_module)
        };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateShaderModule (blit) failed: {res}"));
        }

        let bindings = [
            VkDescriptorSetLayoutBinding {
                binding: 0,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                p_immutable_samplers: ptr::null(),
            },
            VkDescriptorSetLayoutBinding {
                binding: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                descriptor_count: 1,
                stage_flags: VK_SHADER_STAGE_COMPUTE_BIT,
                p_immutable_samplers: ptr::null(),
            },
        ];
        let dsl_info = VkDescriptorSetLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            binding_count: bindings.len() as u32,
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
            return Err(format!("vkCreateDescriptorSetLayout (blit) failed: {res}"));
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
            return Err(format!("vkCreatePipelineLayout (blit) failed: {res}"));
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
            return Err(format!("vkCreateComputePipelines (blit) failed: {res}"));
        }

        self.blit_rgb_pipeline = Some(VulkanPipeline {
            shader_module,
            descriptor_set_layout,
            pipeline_layout,
            pipeline,
            binding_count: 2,
        });
        Ok((descriptor_set_layout, pipeline_layout, pipeline))
    }

    /// Converts a GPU-resident `[h, w, 3]f32` `VulkanBuffer` directly into a 2D
    /// `RGBA8` `VulkanTexture` on the GPU via a storage-image compute pass with
    /// zero host readback and zero staging-buffer re-upload.
    pub fn blit_buffer_to_texture(
        &mut self,
        tex: &mut VulkanTexture,
        buf: &VulkanBuffer,
    ) -> Result<(), String> {
        let expected = (tex.width as usize)
            .checked_mul(tex.height as usize)
            .and_then(|n| n.checked_mul(12))
            .ok_or_else(|| "blit buffer byte length overflow".to_string())?;
        if buf.size != expected {
            return Err(format!(
                "blit buffer byte length {} does not match {}x{}x3xf32 ({} bytes)",
                buf.size, tex.width, tex.height, expected
            ));
        }
        let (desc_layout, pipe_layout, pipeline) = self.ensure_blit_rgb_pipeline()?;

        let pool_sizes = [
            VkDescriptorPoolSize {
                ty: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                descriptor_count: 1,
            },
            VkDescriptorPoolSize {
                ty: VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                descriptor_count: 1,
            },
        ];
        let dp_info = VkDescriptorPoolCreateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            max_sets: 1,
            pool_size_count: pool_sizes.len() as u32,
            p_pool_sizes: pool_sizes.as_ptr(),
        };
        let mut desc_pool: VkDescriptorPool = 0;
        let res = unsafe {
            (self.create_descriptor_pool)(self.device, &dp_info, ptr::null(), &mut desc_pool)
        };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateDescriptorPool (blit) failed: {res}"));
        }

        let ds_alloc = VkDescriptorSetAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_ALLOCATE_INFO,
            p_next: ptr::null(),
            descriptor_pool: desc_pool,
            descriptor_set_count: 1,
            p_set_layouts: &desc_layout,
        };
        let mut desc_set: VkDescriptorSet = 0;
        let res = unsafe { (self.allocate_descriptor_sets)(self.device, &ds_alloc, &mut desc_set) };
        if res != VK_SUCCESS {
            unsafe { (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null()) };
            return Err(format!("vkAllocateDescriptorSets (blit) failed: {res}"));
        }

        let buf_info = VkDescriptorBufferInfo {
            buffer: buf.buffer,
            offset: 0,
            range: VK_WHOLE_SIZE,
        };
        let img_info = VkDescriptorImageInfo {
            sampler: 0,
            image_view: tex.view,
            image_layout: VK_IMAGE_LAYOUT_GENERAL,
        };
        let writes = [
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: desc_set,
                dst_binding: 0,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_BUFFER,
                p_image_info: ptr::null(),
                p_buffer_info: &buf_info,
                p_texel_buffer_view: ptr::null(),
            },
            VkWriteDescriptorSet {
                s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                p_next: ptr::null(),
                dst_set: desc_set,
                dst_binding: 1,
                dst_array_element: 0,
                descriptor_count: 1,
                descriptor_type: VK_DESCRIPTOR_TYPE_STORAGE_IMAGE,
                p_image_info: (&img_info as *const VkDescriptorImageInfo).cast::<c_void>(),
                p_buffer_info: ptr::null(),
                p_texel_buffer_view: ptr::null(),
            },
        ];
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
            return Err(format!("vkAllocateCommandBuffers (blit) failed: {res}"));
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
            return Err(format!("vkBeginCommandBuffer (blit) failed: {res}"));
        }

        let subresource = VkImageSubresourceRange {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let to_general = VkImageMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_SHADER_READ_BIT,
            dst_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
            old_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            new_layout: VK_IMAGE_LAYOUT_GENERAL,
            src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            image: tex.image,
            subresource_range: subresource,
        };
        let to_sampled = VkImageMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_SHADER_WRITE_BIT,
            dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
            old_layout: VK_IMAGE_LAYOUT_GENERAL,
            new_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            image: tex.image,
            subresource_range: subresource,
        };

        unsafe {
            (self.cmd_pipeline_barrier)(
                cmd,
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                0,
                0,
                ptr::null(),
                0,
                ptr::null(),
                1,
                (&to_general as *const VkImageMemoryBarrier).cast::<c_void>(),
            );
            (self.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_COMPUTE, pipeline);
            (self.cmd_bind_descriptor_sets)(
                cmd,
                VK_PIPELINE_BIND_POINT_COMPUTE,
                pipe_layout,
                0,
                1,
                &desc_set,
                0,
                ptr::null(),
            );
            (self.cmd_dispatch)(cmd, tex.width.div_ceil(16), tex.height.div_ceil(16), 1);
            (self.cmd_pipeline_barrier)(
                cmd,
                VK_PIPELINE_STAGE_COMPUTE_SHADER_BIT,
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                0,
                0,
                ptr::null(),
                0,
                ptr::null(),
                1,
                (&to_sampled as *const VkImageMemoryBarrier).cast::<c_void>(),
            );
        }

        let res = unsafe { (self.end_command_buffer)(cmd) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd);
                (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null());
            }
            return Err(format!("vkEndCommandBuffer (blit) failed: {res}"));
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
            VK_SUCCESS
        };
        unsafe {
            (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd);
            (self.destroy_descriptor_pool)(self.device, desc_pool, ptr::null());
        }
        if submit_res != VK_SUCCESS {
            return Err(format!("vkQueueSubmit (blit) failed: {submit_res}"));
        }
        if wait_res != VK_SUCCESS {
            return Err(format!("vkQueueWaitIdle (blit) failed: {wait_res}"));
        }
        self.stats.dispatches += 1;
        Ok(())
    }

    /// Destroys a [`VulkanTexture`] created by [`Self::create_texture_rgba8`].
    pub fn destroy_texture(&self, tex: VulkanTexture) {
        if let Some(gfx) = self.graphics.as_ref() {
            unsafe {
                if tex.view != 0 {
                    (gfx.destroy_image_view)(self.device, tex.view, ptr::null());
                }
                if tex.image != 0 {
                    (gfx.destroy_image)(self.device, tex.image, ptr::null());
                }
            }
        }
        if tex.memory != 0 {
            unsafe { (self.free_memory)(self.device, tex.memory, ptr::null()) };
        }
    }

    fn upload_texture_pixels(
        &mut self,
        tex: &mut VulkanTexture,
        rgba8: &[u8],
        old_layout: u32,
    ) -> Result<(), String> {
        let Some(gfx) = self.graphics.as_ref() else {
            return Err("Vulkan device does not support graphics rendering".to_string());
        };
        let cmd_copy_buffer_to_image = gfx.cmd_copy_buffer_to_image;
        let staging = self.upload_with_usage(rgba8, VK_BUFFER_USAGE_TRANSFER_SRC_BIT)?;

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
            self.destroy_buffer(staging);
            return Err(format!("vkAllocateCommandBuffers (texture) failed: {res}"));
        }

        let begin_info = VkCommandBufferBeginInfo {
            s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
            p_next: ptr::null(),
            flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
            p_inheritance_info: ptr::null(),
        };
        let res = unsafe { (self.begin_command_buffer)(cmd, &begin_info) };
        if res != VK_SUCCESS {
            unsafe { (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd) };
            self.destroy_buffer(staging);
            return Err(format!("vkBeginCommandBuffer (texture) failed: {res}"));
        }

        let subresource = VkImageSubresourceRange {
            aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
            base_mip_level: 0,
            level_count: 1,
            base_array_layer: 0,
            layer_count: 1,
        };
        let (src_stage, src_access) = if old_layout == VK_IMAGE_LAYOUT_UNDEFINED {
            (VK_PIPELINE_STAGE_TOP_OF_PIPE_BIT, 0)
        } else {
            (
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                VK_ACCESS_SHADER_READ_BIT,
            )
        };
        let to_dst = VkImageMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: src_access,
            dst_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
            old_layout,
            new_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            image: tex.image,
            subresource_range: subresource,
        };
        let copy_region = VkBufferImageCopy {
            buffer_offset: 0,
            buffer_row_length: 0,
            buffer_image_height: 0,
            image_subresource: VkImageSubresourceLayers {
                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                mip_level: 0,
                base_array_layer: 0,
                layer_count: 1,
            },
            image_offset: VkOffset3D { x: 0, y: 0, z: 0 },
            image_extent: VkExtent3D {
                width: tex.width,
                height: tex.height,
                depth: 1,
            },
        };
        let to_read = VkImageMemoryBarrier {
            s_type: VK_STRUCTURE_TYPE_IMAGE_MEMORY_BARRIER,
            p_next: ptr::null(),
            src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
            dst_access_mask: VK_ACCESS_SHADER_READ_BIT,
            old_layout: VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
            new_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
            src_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            dst_queue_family_index: VK_QUEUE_FAMILY_IGNORED,
            image: tex.image,
            subresource_range: subresource,
        };
        unsafe {
            (self.cmd_pipeline_barrier)(
                cmd,
                src_stage,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                0,
                0,
                ptr::null(),
                0,
                ptr::null(),
                1,
                (&to_dst as *const VkImageMemoryBarrier).cast::<c_void>(),
            );
            cmd_copy_buffer_to_image(
                cmd,
                staging.buffer,
                tex.image,
                VK_IMAGE_LAYOUT_TRANSFER_DST_OPTIMAL,
                1,
                &copy_region,
            );
            (self.cmd_pipeline_barrier)(
                cmd,
                VK_PIPELINE_STAGE_TRANSFER_BIT,
                VK_PIPELINE_STAGE_FRAGMENT_SHADER_BIT,
                0,
                0,
                ptr::null(),
                0,
                ptr::null(),
                1,
                (&to_read as *const VkImageMemoryBarrier).cast::<c_void>(),
            );
        }

        let res = unsafe { (self.end_command_buffer)(cmd) };
        if res != VK_SUCCESS {
            unsafe { (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd) };
            self.destroy_buffer(staging);
            return Err(format!("vkEndCommandBuffer (texture) failed: {res}"));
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
        unsafe { (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd) };
        self.destroy_buffer(staging);
        if wait_res != VK_SUCCESS {
            return Err(format!(
                "vkQueueSubmit / vkQueueWaitIdle (texture) failed: {wait_res}"
            ));
        }
        Ok(())
    }

    /// Executes a headless offscreen graphics render pass into a
    /// `VK_FORMAT_R8G8B8A8_UNORM` image of size `width x height`, clears to
    /// `clear_color`, executes all `draws`, and reads back `width * height * 4`
    /// RGBA8 bytes (top-to-bottom row order, clip-space +Y pointing up).
    pub fn render_offscreen(
        &mut self,
        width: u32,
        height: u32,
        clear_color: [f32; 4],
        draws: &[OffscreenDraw<'_>],
    ) -> Result<Vec<u8>, String> {
        let ops: Vec<VulkanFrameOp<'_>> = draws
            .iter()
            .map(|d| {
                VulkanFrameOp::Mesh(OffscreenDraw {
                    pipeline: d.pipeline,
                    vertex_bytes: d.vertex_bytes,
                    vertex_count: d.vertex_count,
                    uniform_bytes: d.uniform_bytes,
                })
            })
            .collect();
        self.render_offscreen_ops(width, height, clear_color, &ops)
    }

    /// Executes an ordered sequence of mesh and 2D textured-quad draws into a
    /// headless offscreen RGBA8 image and reads back the pixels.
    pub fn render_offscreen_ops(
        &mut self,
        width: u32,
        height: u32,
        clear_color: [f32; 4],
        ops: &[VulkanFrameOp<'_>],
    ) -> Result<Vec<u8>, String> {
        if width == 0 || height == 0 {
            return Err(format!("invalid offscreen dimensions {width}x{height}"));
        }
        let Some(gfx) = self.graphics.as_ref() else {
            return Err("Vulkan device does not support graphics rendering".to_string());
        };
        let create_image = gfx.create_image;
        let destroy_image = gfx.destroy_image;
        let get_image_memory_requirements = gfx.get_image_memory_requirements;
        let bind_image_memory = gfx.bind_image_memory;
        let create_image_view = gfx.create_image_view;
        let destroy_image_view = gfx.destroy_image_view;
        let create_render_pass = gfx.create_render_pass;
        let destroy_render_pass = gfx.destroy_render_pass;
        let create_framebuffer = gfx.create_framebuffer;
        let destroy_framebuffer = gfx.destroy_framebuffer;
        let cmd_begin_render_pass = gfx.cmd_begin_render_pass;
        let cmd_end_render_pass = gfx.cmd_end_render_pass;
        let cmd_bind_vertex_buffers = gfx.cmd_bind_vertex_buffers;
        let cmd_draw = gfx.cmd_draw;
        let cmd_copy_image_to_buffer = gfx.cmd_copy_image_to_buffer;

        // 1. Create offscreen RGBA8 color attachment image.
        let img_info = VkImageCreateInfo {
            s_type: VK_STRUCTURE_TYPE_IMAGE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image_type: VK_IMAGE_TYPE_2D,
            format: VK_FORMAT_R8G8B8A8_UNORM,
            extent: VkExtent3D {
                width,
                height,
                depth: 1,
            },
            mip_levels: 1,
            array_layers: 1,
            samples: VK_SAMPLE_COUNT_1_BIT,
            tiling: VK_IMAGE_TILING_OPTIMAL,
            usage: VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT | VK_IMAGE_USAGE_TRANSFER_SRC_BIT,
            sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
        };
        let mut image: VkImage = 0;
        let res = unsafe { create_image(self.device, &img_info, ptr::null(), &mut image) };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateImage failed: {res}"));
        }

        let mut img_reqs = VkMemoryRequirements::default();
        unsafe { get_image_memory_requirements(self.device, image, &mut img_reqs) };
        let Some(img_mem_idx) = self.find_memory_type(img_reqs.memory_type_bits, 0) else {
            unsafe { destroy_image(self.device, image, ptr::null()) };
            return Err("no compatible Vulkan memory type for offscreen image".to_string());
        };
        let img_alloc = VkMemoryAllocateInfo {
            s_type: VK_STRUCTURE_TYPE_MEMORY_ALLOCATE_INFO,
            p_next: ptr::null(),
            allocation_size: img_reqs.size,
            memory_type_index: img_mem_idx,
        };
        let mut img_mem: VkDeviceMemory = 0;
        let res =
            unsafe { (self.allocate_memory)(self.device, &img_alloc, ptr::null(), &mut img_mem) };
        if res != VK_SUCCESS {
            unsafe { destroy_image(self.device, image, ptr::null()) };
            return Err(format!("vkAllocateMemory for image failed: {res}"));
        }
        let res = unsafe { bind_image_memory(self.device, image, img_mem, 0) };
        if res != VK_SUCCESS {
            unsafe {
                (self.free_memory)(self.device, img_mem, ptr::null());
                destroy_image(self.device, image, ptr::null());
            }
            return Err(format!("vkBindImageMemory failed: {res}"));
        }

        // 2. Create image view, render pass, framebuffer, and readback staging buffer.
        let view_info = VkImageViewCreateInfo {
            s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            image,
            view_type: VK_IMAGE_VIEW_TYPE_2D,
            format: VK_FORMAT_R8G8B8A8_UNORM,
            components: VkComponentMapping {
                r: 0,
                g: 0,
                b: 0,
                a: 0,
            },
            subresource_range: VkImageSubresourceRange {
                aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                base_mip_level: 0,
                level_count: 1,
                base_array_layer: 0,
                layer_count: 1,
            },
        };
        let mut image_view: VkImageView = 0;
        let mut render_pass: VkRenderPass = 0;
        let mut framebuffer: VkFramebuffer = 0;
        let mut staging: Option<VulkanBuffer> = None;

        let mut prepared: Vec<PreparedVulkanOp> = Vec::with_capacity(ops.len());

        let result: Result<Vec<u8>, String> = (|| {
            let res =
                unsafe { create_image_view(self.device, &view_info, ptr::null(), &mut image_view) };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateImageView failed: {res}"));
            }

            let attachment = VkAttachmentDescription {
                flags: 0,
                format: VK_FORMAT_R8G8B8A8_UNORM,
                samples: VK_SAMPLE_COUNT_1_BIT,
                load_op: VK_ATTACHMENT_LOAD_OP_CLEAR,
                store_op: VK_ATTACHMENT_STORE_OP_STORE,
                stencil_load_op: VK_ATTACHMENT_LOAD_OP_DONT_CARE,
                stencil_store_op: VK_ATTACHMENT_STORE_OP_DONT_CARE,
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                final_layout: VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
            };
            let color_ref = VkAttachmentReference {
                attachment: 0,
                layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            };
            let subpass = VkSubpassDescription {
                flags: 0,
                pipeline_bind_point: VK_PIPELINE_BIND_POINT_GRAPHICS,
                input_attachment_count: 0,
                p_input_attachments: ptr::null(),
                color_attachment_count: 1,
                p_color_attachments: &color_ref,
                p_resolve_attachments: ptr::null(),
                p_depth_stencil_attachment: ptr::null(),
                preserve_attachment_count: 0,
                p_preserve_attachments: ptr::null(),
            };
            const VK_SUBPASS_EXTERNAL: u32 = u32::MAX;
            const VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT: u32 = 0x0000_0400;
            const VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT: u32 = 0x0000_0100;
            const VK_ACCESS_TRANSFER_READ_BIT: u32 = 0x0000_0800;
            let dependency = VkSubpassDependency {
                src_subpass: 0,
                dst_subpass: VK_SUBPASS_EXTERNAL,
                src_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                dst_stage_mask: VK_PIPELINE_STAGE_TRANSFER_BIT,
                src_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                dst_access_mask: VK_ACCESS_TRANSFER_READ_BIT,
                dependency_flags: 0,
            };
            let rp_info = VkRenderPassCreateInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                attachment_count: 1,
                p_attachments: &attachment,
                subpass_count: 1,
                p_subpasses: &subpass,
                dependency_count: 1,
                p_dependencies: &dependency,
            };
            let res =
                unsafe { create_render_pass(self.device, &rp_info, ptr::null(), &mut render_pass) };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateRenderPass failed: {res}"));
            }

            let fb_info = VkFramebufferCreateInfo {
                s_type: VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                render_pass,
                attachment_count: 1,
                p_attachments: &image_view,
                width,
                height,
                layers: 1,
            };
            let res =
                unsafe { create_framebuffer(self.device, &fb_info, ptr::null(), &mut framebuffer) };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateFramebuffer failed: {res}"));
            }

            let pixel_bytes = (width as usize) * (height as usize) * 4;
            staging = Some(self.alloc_buffer_usage(pixel_bytes, VK_BUFFER_USAGE_TRANSFER_DST_BIT)?);

            // 3. Prepare pipelines and vertex/uniform buffers for each draw.
            for op in ops {
                if let Some(p) = self.prepare_vulkan_op(
                    render_pass,
                    VK_FORMAT_R8G8B8A8_UNORM,
                    width,
                    height,
                    op,
                )? {
                    prepared.push(p);
                }
            }

            // 4. Record command buffer: render pass + draws + copy to staging buffer.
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
                return Err(format!("vkAllocateCommandBuffers failed: {res}"));
            }

            let begin_info = VkCommandBufferBeginInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                p_next: ptr::null(),
                flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                p_inheritance_info: ptr::null(),
            };
            let res = unsafe { (self.begin_command_buffer)(cmd, &begin_info) };
            if res != VK_SUCCESS {
                unsafe { (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd) };
                return Err(format!("vkBeginCommandBuffer failed: {res}"));
            }

            let clear_val = VkClearValue {
                color_float32: clear_color,
            };
            let rp_begin = VkRenderPassBeginInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                p_next: ptr::null(),
                render_pass,
                framebuffer,
                render_area: VkRect2D {
                    offset: VkOffset2D { x: 0, y: 0 },
                    extent: VkExtent2D { width, height },
                },
                clear_value_count: 1,
                p_clear_values: &clear_val,
            };
            unsafe {
                cmd_begin_render_pass(cmd, &rp_begin, VK_SUBPASS_CONTENTS_INLINE);
                for d in &prepared {
                    (self.cmd_bind_pipeline)(cmd, VK_PIPELINE_BIND_POINT_GRAPHICS, d.pipeline);
                    if d.desc_set != 0 {
                        (self.cmd_bind_descriptor_sets)(
                            cmd,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            d.pipe_layout,
                            0,
                            1,
                            &d.desc_set,
                            0,
                            ptr::null(),
                        );
                    }
                    let offset: VkDeviceSize = 0;
                    cmd_bind_vertex_buffers(cmd, 0, 1, &d.vertex_buf.buffer, &offset);
                    cmd_draw(cmd, d.vertex_count, 1, 0, 0);
                }
                cmd_end_render_pass(cmd);

                let copy_region = VkBufferImageCopy {
                    buffer_offset: 0,
                    buffer_row_length: 0,
                    buffer_image_height: 0,
                    image_subresource: VkImageSubresourceLayers {
                        aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                        mip_level: 0,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                    image_offset: VkOffset3D { x: 0, y: 0, z: 0 },
                    image_extent: VkExtent3D {
                        width,
                        height,
                        depth: 1,
                    },
                };
                let stg_buf = staging.as_ref().expect("staging allocated").buffer;
                cmd_copy_image_to_buffer(
                    cmd,
                    image,
                    VK_IMAGE_LAYOUT_TRANSFER_SRC_OPTIMAL,
                    stg_buf,
                    1,
                    &copy_region,
                );

                let barrier = VkMemoryBarrier {
                    s_type: VK_STRUCTURE_TYPE_MEMORY_BARRIER,
                    p_next: ptr::null(),
                    src_access_mask: VK_ACCESS_TRANSFER_WRITE_BIT,
                    dst_access_mask: VK_ACCESS_HOST_READ_BIT,
                };
                (self.cmd_pipeline_barrier)(
                    cmd,
                    VK_PIPELINE_STAGE_TRANSFER_BIT,
                    VK_PIPELINE_STAGE_HOST_BIT,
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
                unsafe { (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd) };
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
            unsafe { (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd) };
            if wait_res != VK_SUCCESS {
                return Err(format!(
                    "vkQueueSubmit / vkQueueWaitIdle failed: {wait_res}"
                ));
            }

            let stg = staging.as_ref().expect("staging allocated");
            self.download(stg)
        })();

        // Clean up all temporary Vulkan resources.
        for d in prepared {
            self.destroy_prepared_op(d);
        }
        if let Some(stg) = staging {
            self.destroy_buffer(stg);
        }
        unsafe {
            if framebuffer != 0 {
                destroy_framebuffer(self.device, framebuffer, ptr::null());
            }
            if render_pass != 0 {
                destroy_render_pass(self.device, render_pass, ptr::null());
            }
            if image_view != 0 {
                destroy_image_view(self.device, image_view, ptr::null());
            }
            destroy_image(self.device, image, ptr::null());
            (self.free_memory)(self.device, img_mem, ptr::null());
        }

        result
    }

    /// Creates a `VK_KHR_win32_surface` and `VK_KHR_swapchain` bound to a
    /// Win32 `HINSTANCE` and `HWND`.
    ///
    /// # Safety
    /// `hinstance` and `hwnd` must be valid Win32 handles that outlive the
    /// returned [`VulkanSwapchain`].
    pub unsafe fn create_win32_swapchain(
        &self,
        hinstance: *mut c_void,
        hwnd: *mut c_void,
        width: u32,
        height: u32,
    ) -> Result<VulkanSwapchain, String> {
        let wsi = self
            .wsi
            .as_ref()
            .ok_or_else(|| "Vulkan context was not created with WSI presentation".to_string())?;
        let create_w32 = wsi
            .create_win32_surface
            .ok_or_else(|| "VK_KHR_win32_surface is not available".to_string())?;
        let info = VkWin32SurfaceCreateInfoKHR {
            s_type: VK_STRUCTURE_TYPE_WIN32_SURFACE_CREATE_INFO_KHR,
            p_next: ptr::null(),
            flags: 0,
            hinstance,
            hwnd,
        };
        let mut vk_surface: VkSurfaceKHR = 0;
        let res = unsafe { create_w32(self.instance, &info, ptr::null(), &mut vk_surface) };
        if res != VK_SUCCESS || vk_surface == 0 {
            return Err(format!("vkCreateWin32SurfaceKHR failed: {res}"));
        }
        self.create_swapchain_for_surface(vk_surface, width, height)
    }

    fn create_swapchain_for_surface(
        &self,
        surface: VkSurfaceKHR,
        requested_width: u32,
        requested_height: u32,
    ) -> Result<VulkanSwapchain, String> {
        let wsi = self
            .wsi
            .as_ref()
            .ok_or_else(|| "Vulkan WSI not initialized".to_string())?;
        let gfx = self
            .graphics
            .as_ref()
            .ok_or_else(|| "Vulkan graphics not initialized".to_string())?;

        let destroy_surf = || unsafe {
            (wsi.destroy_surface)(self.instance, surface, ptr::null());
        };

        let mut supported: VkBool32 = 0;
        let res = unsafe {
            (wsi.get_surface_support)(
                self.physical_device,
                self.queue_family_index,
                surface,
                &mut supported,
            )
        };
        if res != VK_SUCCESS || supported == 0 {
            destroy_surf();
            return Err("Vulkan queue family does not support surface presentation".to_string());
        }

        let mut caps = VkSurfaceCapabilitiesKHR::default();
        let res =
            unsafe { (wsi.get_surface_capabilities)(self.physical_device, surface, &mut caps) };
        if res != VK_SUCCESS {
            destroy_surf();
            return Err(format!(
                "vkGetPhysicalDeviceSurfaceCapabilitiesKHR failed: {res}"
            ));
        }

        let mut fmt_count: u32 = 0;
        let _ = unsafe {
            (wsi.get_surface_formats)(
                self.physical_device,
                surface,
                &mut fmt_count,
                ptr::null_mut(),
            )
        };
        let mut formats = vec![VkSurfaceFormatKHR::default(); fmt_count as usize];
        if fmt_count > 0 {
            let _ = unsafe {
                (wsi.get_surface_formats)(
                    self.physical_device,
                    surface,
                    &mut fmt_count,
                    formats.as_mut_ptr(),
                )
            };
        }
        let chosen_fmt = formats
            .iter()
            .copied()
            .find(|f| {
                (f.format == VK_FORMAT_B8G8R8A8_UNORM || f.format == VK_FORMAT_R8G8B8A8_UNORM)
                    && f.color_space == VK_COLOR_SPACE_SRGB_NONLINEAR_KHR
            })
            .or_else(|| formats.first().copied())
            .unwrap_or(VkSurfaceFormatKHR {
                format: VK_FORMAT_B8G8R8A8_UNORM,
                color_space: VK_COLOR_SPACE_SRGB_NONLINEAR_KHR,
            });

        let width = if caps.current_extent.width != u32::MAX && caps.current_extent.width > 0 {
            caps.current_extent.width
        } else {
            requested_width
                .max(caps.min_image_extent.width.max(1))
                .min(caps.max_image_extent.width.max(1))
        };
        let height = if caps.current_extent.height != u32::MAX && caps.current_extent.height > 0 {
            caps.current_extent.height
        } else {
            requested_height
                .max(caps.min_image_extent.height.max(1))
                .min(caps.max_image_extent.height.max(1))
        };

        let mut image_count = caps.min_image_count.saturating_add(1).max(2);
        if caps.max_image_count > 0 && image_count > caps.max_image_count {
            image_count = caps.max_image_count;
        }
        let pre_transform = if caps.current_transform != 0 {
            caps.current_transform
        } else {
            VK_SURFACE_TRANSFORM_IDENTITY_BIT_KHR
        };

        let composite_alpha = [
            VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR,
            VK_COMPOSITE_ALPHA_PRE_MULTIPLIED_BIT_KHR,
            VK_COMPOSITE_ALPHA_POST_MULTIPLIED_BIT_KHR,
            VK_COMPOSITE_ALPHA_INHERIT_BIT_KHR,
        ]
        .into_iter()
        .find(|&bit| (caps.supported_composite_alpha & bit) != 0)
        .unwrap_or(VK_COMPOSITE_ALPHA_OPAQUE_BIT_KHR);

        let sc_info = VkSwapchainCreateInfoKHR {
            s_type: VK_STRUCTURE_TYPE_SWAPCHAIN_CREATE_INFO_KHR,
            p_next: ptr::null(),
            flags: 0,
            surface,
            min_image_count: image_count,
            image_format: chosen_fmt.format,
            image_color_space: chosen_fmt.color_space,
            image_extent: VkExtent2D { width, height },
            image_array_layers: 1,
            image_usage: VK_IMAGE_USAGE_COLOR_ATTACHMENT_BIT,
            image_sharing_mode: VK_SHARING_MODE_EXCLUSIVE,
            queue_family_index_count: 0,
            p_queue_family_indices: ptr::null(),
            pre_transform,
            composite_alpha,
            present_mode: VK_PRESENT_MODE_FIFO_KHR,
            clipped: 1,
            old_swapchain: 0,
        };
        let mut swapchain: VkSwapchainKHR = 0;
        let res =
            unsafe { (wsi.create_swapchain)(self.device, &sc_info, ptr::null(), &mut swapchain) };
        if res != VK_SUCCESS || swapchain == 0 {
            destroy_surf();
            return Err(format!("vkCreateSwapchainKHR failed: {res}"));
        }

        let mut sc = VulkanSwapchain {
            surface,
            swapchain,
            format: chosen_fmt.format,
            width,
            height,
            render_pass: 0,
            image_views: Vec::new(),
            framebuffers: Vec::new(),
            image_available: 0,
            render_finished: 0,
            in_flight_fence: 0,
        };

        let init_res: Result<(), String> = (|| {
            let mut sc_img_count: u32 = 0;
            let res = unsafe {
                (wsi.get_swapchain_images)(
                    self.device,
                    swapchain,
                    &mut sc_img_count,
                    ptr::null_mut(),
                )
            };
            if res != VK_SUCCESS || sc_img_count == 0 {
                return Err(format!("vkGetSwapchainImagesKHR count failed: {res}"));
            }
            let mut images = vec![0u64; sc_img_count as usize];
            let res = unsafe {
                (wsi.get_swapchain_images)(
                    self.device,
                    swapchain,
                    &mut sc_img_count,
                    images.as_mut_ptr(),
                )
            };
            if res != VK_SUCCESS {
                return Err(format!("vkGetSwapchainImagesKHR failed: {res}"));
            }

            let attachment = VkAttachmentDescription {
                flags: 0,
                format: chosen_fmt.format,
                samples: VK_SAMPLE_COUNT_1_BIT,
                load_op: VK_ATTACHMENT_LOAD_OP_CLEAR,
                store_op: VK_ATTACHMENT_STORE_OP_STORE,
                stencil_load_op: VK_ATTACHMENT_LOAD_OP_DONT_CARE,
                stencil_store_op: VK_ATTACHMENT_STORE_OP_DONT_CARE,
                initial_layout: VK_IMAGE_LAYOUT_UNDEFINED,
                final_layout: VK_IMAGE_LAYOUT_PRESENT_SRC_KHR,
            };
            let color_ref = VkAttachmentReference {
                attachment: 0,
                layout: VK_IMAGE_LAYOUT_COLOR_ATTACHMENT_OPTIMAL,
            };
            let subpass = VkSubpassDescription {
                flags: 0,
                pipeline_bind_point: VK_PIPELINE_BIND_POINT_GRAPHICS,
                input_attachment_count: 0,
                p_input_attachments: ptr::null(),
                color_attachment_count: 1,
                p_color_attachments: &color_ref,
                p_resolve_attachments: ptr::null(),
                p_depth_stencil_attachment: ptr::null(),
                preserve_attachment_count: 0,
                p_preserve_attachments: ptr::null(),
            };
            let dependency = VkSubpassDependency {
                src_subpass: u32::MAX,
                dst_subpass: 0,
                src_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                dst_stage_mask: VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT,
                src_access_mask: 0,
                dst_access_mask: VK_ACCESS_COLOR_ATTACHMENT_WRITE_BIT,
                dependency_flags: 0,
            };
            let rp_info = VkRenderPassCreateInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                attachment_count: 1,
                p_attachments: &attachment,
                subpass_count: 1,
                p_subpasses: &subpass,
                dependency_count: 1,
                p_dependencies: &dependency,
            };
            let res = unsafe {
                (gfx.create_render_pass)(self.device, &rp_info, ptr::null(), &mut sc.render_pass)
            };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateRenderPass (swapchain) failed: {res}"));
            }

            for img in images {
                let view_info = VkImageViewCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_IMAGE_VIEW_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    image: img,
                    view_type: VK_IMAGE_VIEW_TYPE_2D,
                    format: chosen_fmt.format,
                    components: VkComponentMapping::default(),
                    subresource_range: VkImageSubresourceRange {
                        aspect_mask: VK_IMAGE_ASPECT_COLOR_BIT,
                        base_mip_level: 0,
                        level_count: 1,
                        base_array_layer: 0,
                        layer_count: 1,
                    },
                };
                let mut view: VkImageView = 0;
                let res = unsafe {
                    (gfx.create_image_view)(self.device, &view_info, ptr::null(), &mut view)
                };
                if res != VK_SUCCESS {
                    return Err(format!("vkCreateImageView (swapchain) failed: {res}"));
                }
                sc.image_views.push(view);

                let fb_info = VkFramebufferCreateInfo {
                    s_type: VK_STRUCTURE_TYPE_FRAMEBUFFER_CREATE_INFO,
                    p_next: ptr::null(),
                    flags: 0,
                    render_pass: sc.render_pass,
                    attachment_count: 1,
                    p_attachments: &view,
                    width,
                    height,
                    layers: 1,
                };
                let mut fb: VkFramebuffer = 0;
                let res = unsafe {
                    (gfx.create_framebuffer)(self.device, &fb_info, ptr::null(), &mut fb)
                };
                if res != VK_SUCCESS {
                    return Err(format!("vkCreateFramebuffer (swapchain) failed: {res}"));
                }
                sc.framebuffers.push(fb);
            }

            let sem_info = VkSemaphoreCreateInfo {
                s_type: VK_STRUCTURE_TYPE_SEMAPHORE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
            };
            let res = unsafe {
                (wsi.create_semaphore)(self.device, &sem_info, ptr::null(), &mut sc.image_available)
            };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateSemaphore (image_available) failed: {res}"));
            }
            let res = unsafe {
                (wsi.create_semaphore)(self.device, &sem_info, ptr::null(), &mut sc.render_finished)
            };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateSemaphore (render_finished) failed: {res}"));
            }
            let fence_info = VkFenceCreateInfo {
                s_type: VK_STRUCTURE_TYPE_FENCE_CREATE_INFO,
                p_next: ptr::null(),
                flags: VK_FENCE_CREATE_SIGNALED_BIT,
            };
            let res = unsafe {
                (wsi.create_fence)(
                    self.device,
                    &fence_info,
                    ptr::null(),
                    &mut sc.in_flight_fence,
                )
            };
            if res != VK_SUCCESS {
                return Err(format!("vkCreateFence failed: {res}"));
            }
            Ok(())
        })();

        if let Err(e) = init_res {
            self.destroy_swapchain(sc);
            return Err(e);
        }
        Ok(sc)
    }

    /// Acquires the next image from `swapchain`, clears it to `clear_color`,
    /// executes `draws`, submits to the graphics queue, and presents the image.
    pub fn present_frame(
        &mut self,
        swapchain: &VulkanSwapchain,
        clear_color: [f32; 4],
        draws: &[OffscreenDraw<'_>],
    ) -> Result<(), String> {
        let ops: Vec<VulkanFrameOp<'_>> = draws
            .iter()
            .map(|d| {
                VulkanFrameOp::Mesh(OffscreenDraw {
                    pipeline: d.pipeline,
                    vertex_bytes: d.vertex_bytes,
                    vertex_count: d.vertex_count,
                    uniform_bytes: d.uniform_bytes,
                })
            })
            .collect();
        self.present_frame_ops(swapchain, clear_color, &ops)
    }

    pub fn present_frame_ops(
        &mut self,
        swapchain: &VulkanSwapchain,
        clear_color: [f32; 4],
        ops: &[VulkanFrameOp<'_>],
    ) -> Result<(), String> {
        let wsi = self
            .wsi
            .as_ref()
            .ok_or_else(|| "Vulkan WSI not initialized".to_string())?;
        let gfx = self
            .graphics
            .as_ref()
            .ok_or_else(|| "Vulkan graphics not initialized".to_string())?;

        let wait_for_fences = wsi.wait_for_fences;
        let reset_fences = wsi.reset_fences;
        let acquire_next_image = wsi.acquire_next_image;
        let queue_present = wsi.queue_present;
        let cmd_begin_render_pass = gfx.cmd_begin_render_pass;
        let cmd_end_render_pass = gfx.cmd_end_render_pass;
        let cmd_bind_vertex_buffers = gfx.cmd_bind_vertex_buffers;
        let cmd_draw = gfx.cmd_draw;

        let res =
            unsafe { wait_for_fences(self.device, 1, &swapchain.in_flight_fence, 1, u64::MAX) };
        if res != VK_SUCCESS {
            return Err(format!("vkWaitForFences failed: {res}"));
        }

        let mut image_index: u32 = 0;
        let res = unsafe {
            acquire_next_image(
                self.device,
                swapchain.swapchain,
                u64::MAX,
                swapchain.image_available,
                0,
                &mut image_index,
            )
        };
        if res != VK_SUCCESS && res != VK_SUBOPTIMAL_KHR {
            return Err(format!("vkAcquireNextImageKHR failed: {res}"));
        }
        let fb = *swapchain
            .framebuffers
            .get(image_index as usize)
            .ok_or_else(|| format!("swapchain image index {image_index} out of bounds"))?;

        let mut prepared: Vec<PreparedVulkanOp> = Vec::with_capacity(ops.len());
        let mut cmd_buf: VkCommandBuffer = ptr::null_mut();
        let mut submitted = false;

        let result: Result<(), String> = (|| {
            for op in ops {
                if let Some(pd) = self.prepare_vulkan_op(
                    swapchain.render_pass,
                    swapchain.format,
                    swapchain.width,
                    swapchain.height,
                    op,
                )? {
                    prepared.push(pd);
                }
            }

            let cb_alloc = VkCommandBufferAllocateInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_ALLOCATE_INFO,
                p_next: ptr::null(),
                command_pool: self.command_pool,
                level: VK_COMMAND_BUFFER_LEVEL_PRIMARY,
                command_buffer_count: 1,
            };
            let res =
                unsafe { (self.allocate_command_buffers)(self.device, &cb_alloc, &mut cmd_buf) };
            if res != VK_SUCCESS {
                return Err(format!("vkAllocateCommandBuffers failed: {res}"));
            }

            let begin_info = VkCommandBufferBeginInfo {
                s_type: VK_STRUCTURE_TYPE_COMMAND_BUFFER_BEGIN_INFO,
                p_next: ptr::null(),
                flags: VK_COMMAND_BUFFER_USAGE_ONE_TIME_SUBMIT_BIT,
                p_inheritance_info: ptr::null(),
            };
            let res = unsafe { (self.begin_command_buffer)(cmd_buf, &begin_info) };
            if res != VK_SUCCESS {
                return Err(format!("vkBeginCommandBuffer failed: {res}"));
            }

            let clear_val = VkClearValue {
                color_float32: clear_color,
            };
            let rp_begin = VkRenderPassBeginInfo {
                s_type: VK_STRUCTURE_TYPE_RENDER_PASS_BEGIN_INFO,
                p_next: ptr::null(),
                render_pass: swapchain.render_pass,
                framebuffer: fb,
                render_area: VkRect2D {
                    offset: VkOffset2D { x: 0, y: 0 },
                    extent: VkExtent2D {
                        width: swapchain.width,
                        height: swapchain.height,
                    },
                },
                clear_value_count: 1,
                p_clear_values: &clear_val,
            };
            unsafe {
                cmd_begin_render_pass(cmd_buf, &rp_begin, VK_SUBPASS_CONTENTS_INLINE);
                for pd in &prepared {
                    (self.cmd_bind_pipeline)(cmd_buf, VK_PIPELINE_BIND_POINT_GRAPHICS, pd.pipeline);
                    if pd.desc_set != 0 {
                        (self.cmd_bind_descriptor_sets)(
                            cmd_buf,
                            VK_PIPELINE_BIND_POINT_GRAPHICS,
                            pd.pipe_layout,
                            0,
                            1,
                            &pd.desc_set,
                            0,
                            ptr::null(),
                        );
                    }
                    let offset: VkDeviceSize = 0;
                    cmd_bind_vertex_buffers(cmd_buf, 0, 1, &pd.vertex_buf.buffer, &offset);
                    cmd_draw(cmd_buf, pd.vertex_count, 1, 0, 0);
                }
                cmd_end_render_pass(cmd_buf);
            }

            let res = unsafe { (self.end_command_buffer)(cmd_buf) };
            if res != VK_SUCCESS {
                return Err(format!("vkEndCommandBuffer failed: {res}"));
            }

            let wait_stage = VK_PIPELINE_STAGE_COLOR_ATTACHMENT_OUTPUT_BIT;
            let submit = VkSubmitInfo {
                s_type: VK_STRUCTURE_TYPE_SUBMIT_INFO,
                p_next: ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &swapchain.image_available,
                p_wait_dst_stage_mask: &wait_stage,
                command_buffer_count: 1,
                p_command_buffers: &cmd_buf,
                signal_semaphore_count: 1,
                p_signal_semaphores: &swapchain.render_finished,
            };
            let res = unsafe { reset_fences(self.device, 1, &swapchain.in_flight_fence) };
            if res != VK_SUCCESS {
                return Err(format!("vkResetFences failed: {res}"));
            }
            let res =
                unsafe { (self.queue_submit)(self.queue, 1, &submit, swapchain.in_flight_fence) };
            if res != VK_SUCCESS {
                return Err(format!("vkQueueSubmit failed: {res}"));
            }
            submitted = true;

            let present_info = VkPresentInfoKHR {
                s_type: VK_STRUCTURE_TYPE_PRESENT_INFO_KHR,
                p_next: ptr::null(),
                wait_semaphore_count: 1,
                p_wait_semaphores: &swapchain.render_finished,
                swapchain_count: 1,
                p_swapchains: &swapchain.swapchain,
                p_image_indices: &image_index,
                p_results: ptr::null_mut(),
            };
            let res = unsafe { queue_present(self.queue, &present_info) };
            if res != VK_SUCCESS && res != VK_SUBOPTIMAL_KHR {
                return Err(format!("vkQueuePresentKHR failed: {res}"));
            }
            self.stats.dispatches += 1;
            Ok(())
        })();

        // If `vkQueueSubmit` succeeded, wait for the GPU queue to finish before
        // destroying transient command buffers, pipelines, descriptors, and
        // vertex/uniform buffers — even if `vkQueuePresentKHR` returned an error.
        if submitted {
            let _ = unsafe { (self.queue_wait_idle)(self.queue) };
        }

        // Release all transient frame resources in reverse order (zero leaks).
        if !cmd_buf.is_null() {
            unsafe {
                (self.free_command_buffers)(self.device, self.command_pool, 1, &cmd_buf);
            }
        }
        for pd in prepared {
            self.destroy_prepared_op(pd);
        }

        result
    }

    fn get_or_create_graphics_pipeline(
        &mut self,
        render_pass: VkRenderPass,
        key: VulkanGraphicsPipelineKey,
    ) -> Result<CachedVulkanGraphicsPipeline, String> {
        if let Some(&cached) = self.graphics_pipelines.get(&key) {
            return Ok(cached);
        }
        let Some(gfx) = self.graphics.as_ref() else {
            return Err("Vulkan device does not support graphics rendering".to_string());
        };
        let create_graphics_pipelines = gfx.create_graphics_pipelines;

        let vs_info = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: key.vertex_words.len() * 4,
            p_code: key.vertex_words.as_ptr(),
        };
        let mut vs_mod: VkShaderModule = 0;
        let res =
            unsafe { (self.create_shader_module)(self.device, &vs_info, ptr::null(), &mut vs_mod) };
        if res != VK_SUCCESS {
            return Err(format!("vkCreateShaderModule (vertex) failed: {res}"));
        }

        let fs_info = VkShaderModuleCreateInfo {
            s_type: VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            code_size: key.fragment_words.len() * 4,
            p_code: key.fragment_words.as_ptr(),
        };
        let mut fs_mod: VkShaderModule = 0;
        let res =
            unsafe { (self.create_shader_module)(self.device, &fs_info, ptr::null(), &mut fs_mod) };
        if res != VK_SUCCESS {
            unsafe { (self.destroy_shader_module)(self.device, vs_mod, ptr::null()) };
            return Err(format!("vkCreateShaderModule (fragment) failed: {res}"));
        }

        let mut desc_layout: VkDescriptorSetLayout = 0;
        let has_desc = !matches!(key.desc_kind, VulkanPipelineDescKind::None);
        if has_desc {
            let (desc_type, stage_flags) = match key.desc_kind {
                VulkanPipelineDescKind::Uniform => (
                    VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER,
                    VK_SHADER_STAGE_VERTEX_BIT | VK_SHADER_STAGE_FRAGMENT_BIT,
                ),
                VulkanPipelineDescKind::Texture => (
                    VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                    VK_SHADER_STAGE_FRAGMENT_BIT,
                ),
                VulkanPipelineDescKind::None => unreachable!(),
            };
            let binding = VkDescriptorSetLayoutBinding {
                binding: 0,
                descriptor_type: desc_type,
                descriptor_count: 1,
                stage_flags,
                p_immutable_samplers: ptr::null(),
            };
            let dsl_info = VkDescriptorSetLayoutCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_SET_LAYOUT_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                binding_count: 1,
                p_bindings: &binding,
            };
            let res = unsafe {
                (self.create_descriptor_set_layout)(
                    self.device,
                    &dsl_info,
                    ptr::null(),
                    &mut desc_layout,
                )
            };
            if res != VK_SUCCESS {
                unsafe {
                    (self.destroy_shader_module)(self.device, fs_mod, ptr::null());
                    (self.destroy_shader_module)(self.device, vs_mod, ptr::null());
                }
                return Err(format!("vkCreateDescriptorSetLayout failed: {res}"));
            }
        }

        let pl_info = VkPipelineLayoutCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_LAYOUT_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            set_layout_count: u32::from(has_desc),
            p_set_layouts: if has_desc { &desc_layout } else { ptr::null() },
            push_constant_range_count: 0,
            p_push_constant_ranges: ptr::null(),
        };
        let mut pipe_layout: VkPipelineLayout = 0;
        let res = unsafe {
            (self.create_pipeline_layout)(self.device, &pl_info, ptr::null(), &mut pipe_layout)
        };
        if res != VK_SUCCESS {
            unsafe {
                if desc_layout != 0 {
                    (self.destroy_descriptor_set_layout)(self.device, desc_layout, ptr::null());
                }
                (self.destroy_shader_module)(self.device, fs_mod, ptr::null());
                (self.destroy_shader_module)(self.device, vs_mod, ptr::null());
            }
            return Err(format!("vkCreatePipelineLayout failed: {res}"));
        }

        let stages = [
            VkPipelineShaderStageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: VK_SHADER_STAGE_VERTEX_BIT,
                module: vs_mod,
                p_name: c"main".as_ptr(),
                p_specialization_info: ptr::null(),
            },
            VkPipelineShaderStageCreateInfo {
                s_type: VK_STRUCTURE_TYPE_PIPELINE_SHADER_STAGE_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                stage: VK_SHADER_STAGE_FRAGMENT_BIT,
                module: fs_mod,
                p_name: c"main".as_ptr(),
                p_specialization_info: ptr::null(),
            },
        ];
        let v_attrs: Vec<VkVertexInputAttributeDescription> = key
            .vertex_attrs
            .iter()
            .map(
                |&(location, format, offset)| VkVertexInputAttributeDescription {
                    location,
                    binding: 0,
                    format,
                    offset,
                },
            )
            .collect();
        let v_binding = VkVertexInputBindingDescription {
            binding: 0,
            stride: key.vertex_stride,
            input_rate: VK_VERTEX_INPUT_RATE_VERTEX,
        };
        let vertex_input = VkPipelineVertexInputStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_VERTEX_INPUT_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            vertex_binding_description_count: u32::from(!v_attrs.is_empty()),
            p_vertex_binding_descriptions: if v_attrs.is_empty() {
                ptr::null()
            } else {
                &v_binding
            },
            vertex_attribute_description_count: v_attrs.len() as u32,
            p_vertex_attribute_descriptions: if v_attrs.is_empty() {
                ptr::null()
            } else {
                v_attrs.as_ptr()
            },
        };
        let input_assembly = VkPipelineInputAssemblyStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_INPUT_ASSEMBLY_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            topology: VK_PRIMITIVE_TOPOLOGY_TRIANGLE_LIST,
            primitive_restart_enable: 0,
        };
        let viewport = VkViewport {
            x: 0.0,
            y: key.height as f32,
            width: key.width as f32,
            height: -(key.height as f32),
            min_depth: 0.0,
            max_depth: 1.0,
        };
        let scissor = VkRect2D {
            offset: VkOffset2D { x: 0, y: 0 },
            extent: VkExtent2D {
                width: key.width,
                height: key.height,
            },
        };
        let viewport_state = VkPipelineViewportStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_VIEWPORT_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            viewport_count: 1,
            p_viewports: &viewport,
            scissor_count: 1,
            p_scissors: &scissor,
        };
        let rasterizer = VkPipelineRasterizationStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_RASTERIZATION_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            depth_clamp_enable: 0,
            rasterizer_discard_enable: 0,
            polygon_mode: VK_POLYGON_MODE_FILL,
            cull_mode: VK_CULL_MODE_NONE,
            front_face: VK_FRONT_FACE_COUNTER_CLOCKWISE,
            depth_bias_enable: 0,
            depth_bias_constant_factor: 0.0,
            depth_bias_clamp: 0.0,
            depth_bias_slope_factor: 0.0,
            line_width: 1.0,
        };
        let multisample = VkPipelineMultisampleStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_MULTISAMPLE_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            rasterization_samples: VK_SAMPLE_COUNT_1_BIT,
            sample_shading_enable: 0,
            min_sample_shading: 1.0,
            p_sample_mask: ptr::null(),
            alpha_to_coverage_enable: 0,
            alpha_to_one_enable: 0,
        };
        let blend_attach = VkPipelineColorBlendAttachmentState {
            blend_enable: 0,
            src_color_blend_factor: 1,
            dst_color_blend_factor: 0,
            color_blend_op: 0,
            src_alpha_blend_factor: 1,
            dst_alpha_blend_factor: 0,
            alpha_blend_op: 0,
            color_write_mask: VK_COLOR_COMPONENT_RGBA_BITS,
        };
        let color_blend = VkPipelineColorBlendStateCreateInfo {
            s_type: VK_STRUCTURE_TYPE_PIPELINE_COLOR_BLEND_STATE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            logic_op_enable: 0,
            logic_op: 0,
            attachment_count: 1,
            p_attachments: &blend_attach,
            blend_constants: [0.0; 4],
        };
        let gp_info = VkGraphicsPipelineCreateInfo {
            s_type: VK_STRUCTURE_TYPE_GRAPHICS_PIPELINE_CREATE_INFO,
            p_next: ptr::null(),
            flags: 0,
            stage_count: 2,
            p_stages: stages.as_ptr(),
            p_vertex_input_state: &vertex_input,
            p_input_assembly_state: &input_assembly,
            p_tessellation_state: ptr::null(),
            p_viewport_state: &viewport_state,
            p_rasterization_state: &rasterizer,
            p_multisample_state: &multisample,
            p_depth_stencil_state: ptr::null(),
            p_color_blend_state: &color_blend,
            p_dynamic_state: ptr::null(),
            layout: pipe_layout,
            render_pass,
            subpass: 0,
            base_pipeline_handle: 0,
            base_pipeline_index: -1,
        };
        let mut pipeline: VkPipeline = 0;
        let res = unsafe {
            create_graphics_pipelines(self.device, 0, 1, &gp_info, ptr::null(), &mut pipeline)
        };
        // Shader modules are only needed during pipeline creation.
        unsafe {
            (self.destroy_shader_module)(self.device, fs_mod, ptr::null());
            (self.destroy_shader_module)(self.device, vs_mod, ptr::null());
        }
        if res != VK_SUCCESS {
            unsafe {
                (self.destroy_pipeline_layout)(self.device, pipe_layout, ptr::null());
                if desc_layout != 0 {
                    (self.destroy_descriptor_set_layout)(self.device, desc_layout, ptr::null());
                }
            }
            return Err(format!("vkCreateGraphicsPipelines failed: {res}"));
        }

        let cached = CachedVulkanGraphicsPipeline {
            desc_layout,
            pipe_layout,
            pipeline,
        };
        self.graphics_pipelines.insert(key, cached);
        self.render_pipeline_compiles += 1;
        Ok(cached)
    }

    fn prepare_vulkan_op(
        &mut self,
        render_pass: VkRenderPass,
        color_format: u32,
        width: u32,
        height: u32,
        op: &VulkanFrameOp<'_>,
    ) -> Result<Option<PreparedVulkanOp>, String> {
        let Some(gfx) = self.graphics.as_ref() else {
            return Err("Vulkan device does not support graphics rendering".to_string());
        };
        let create_sampler = gfx.create_sampler;
        let destroy_sampler = gfx.destroy_sampler;

        enum DescKind<'a> {
            None,
            Uniform(&'a [u8], u32),
            Texture(&'a VulkanTexture),
        }

        let (key, vertex_bytes_owned, vertex_count, desc_kind) = match op {
            VulkanFrameOp::Mesh(draw) => {
                let spec = &draw.pipeline.spec;
                let key = VulkanGraphicsPipelineKey::from_mesh_pipeline(
                    draw.pipeline,
                    color_format,
                    width,
                    height,
                );
                let desc_kind = if !spec.uniform_fields.is_empty() {
                    DescKind::Uniform(draw.uniform_bytes, spec.uniform_size)
                } else {
                    DescKind::None
                };
                (
                    key,
                    draw.vertex_bytes.to_vec(),
                    draw.vertex_count,
                    desc_kind,
                )
            }
            VulkanFrameOp::Texture(td) => {
                if !(td.min[0] < td.max[0] && td.min[1] < td.max[1]) {
                    return Ok(None);
                }
                let key = VulkanGraphicsPipelineKey::for_textured_quad(color_format, width, height);
                let vertex_bytes_owned =
                    super::metal::textured_quad_vertex_bytes(td.min, td.max).to_vec();
                (key, vertex_bytes_owned, 6, DescKind::Texture(td.texture))
            }
        };

        let cached = self.get_or_create_graphics_pipeline(render_pass, key)?;

        let mut desc_pool: VkDescriptorPool = 0;
        let mut desc_set: VkDescriptorSet = 0;
        let mut uniform_buf: Option<VulkanBuffer> = None;
        let mut sampler: VkSampler = 0;

        let cleanup_transient =
            |ctx: &Self, sampler: VkSampler, ubo: Option<VulkanBuffer>, dp: VkDescriptorPool| {
                if let Some(u) = ubo {
                    ctx.destroy_buffer(u);
                }
                unsafe {
                    if dp != 0 {
                        (ctx.destroy_descriptor_pool)(ctx.device, dp, ptr::null());
                    }
                    if sampler != 0 {
                        destroy_sampler(ctx.device, sampler, ptr::null());
                    }
                }
            };

        if cached.desc_layout != 0 {
            let desc_type = match desc_kind {
                DescKind::Uniform(..) => VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER,
                DescKind::Texture(_) => VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                DescKind::None => unreachable!(),
            };
            let pool_size = VkDescriptorPoolSize {
                ty: desc_type,
                descriptor_count: 1,
            };
            let dp_info = VkDescriptorPoolCreateInfo {
                s_type: VK_STRUCTURE_TYPE_DESCRIPTOR_POOL_CREATE_INFO,
                p_next: ptr::null(),
                flags: 0,
                max_sets: 1,
                pool_size_count: 1,
                p_pool_sizes: &pool_size,
            };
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
                p_set_layouts: &cached.desc_layout,
            };
            let res =
                unsafe { (self.allocate_descriptor_sets)(self.device, &ds_alloc, &mut desc_set) };
            if res != VK_SUCCESS {
                cleanup_transient(self, 0, None, desc_pool);
                return Err(format!("vkAllocateDescriptorSets failed: {res}"));
            }

            match desc_kind {
                DescKind::Uniform(uniform_bytes, uniform_size) => {
                    let mut ubo_data = uniform_bytes.to_vec();
                    let min_len = (uniform_size as usize).max(16);
                    if ubo_data.len() < min_len {
                        ubo_data.resize(min_len, 0);
                    }
                    let ubo = match self
                        .upload_with_usage(&ubo_data, VK_BUFFER_USAGE_UNIFORM_BUFFER_BIT)
                    {
                        Ok(b) => b,
                        Err(e) => {
                            cleanup_transient(self, 0, None, desc_pool);
                            return Err(e);
                        }
                    };
                    let buf_info = VkDescriptorBufferInfo {
                        buffer: ubo.buffer,
                        offset: 0,
                        range: ubo_data.len() as VkDeviceSize,
                    };
                    let write = VkWriteDescriptorSet {
                        s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                        p_next: ptr::null(),
                        dst_set: desc_set,
                        dst_binding: 0,
                        dst_array_element: 0,
                        descriptor_count: 1,
                        descriptor_type: VK_DESCRIPTOR_TYPE_UNIFORM_BUFFER,
                        p_image_info: ptr::null(),
                        p_buffer_info: &buf_info,
                        p_texel_buffer_view: ptr::null(),
                    };
                    unsafe {
                        (self.update_descriptor_sets)(self.device, 1, &write, 0, ptr::null())
                    };
                    uniform_buf = Some(ubo);
                }
                DescKind::Texture(tex) => {
                    let samp_info = VkSamplerCreateInfo {
                        s_type: VK_STRUCTURE_TYPE_SAMPLER_CREATE_INFO,
                        p_next: ptr::null(),
                        flags: 0,
                        mag_filter: VK_FILTER_NEAREST,
                        min_filter: VK_FILTER_NEAREST,
                        mipmap_mode: VK_SAMPLER_MIPMAP_MODE_NEAREST,
                        address_mode_u: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
                        address_mode_v: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
                        address_mode_w: VK_SAMPLER_ADDRESS_MODE_CLAMP_TO_EDGE,
                        mip_lod_bias: 0.0,
                        anisotropy_enable: 0,
                        max_anisotropy: 1.0,
                        compare_enable: 0,
                        compare_op: 0,
                        min_lod: 0.0,
                        max_lod: 0.0,
                        border_color: 0,
                        unnormalized_coordinates: 0,
                    };
                    let res = unsafe {
                        create_sampler(self.device, &samp_info, ptr::null(), &mut sampler)
                    };
                    if res != VK_SUCCESS {
                        cleanup_transient(self, 0, None, desc_pool);
                        return Err(format!("vkCreateSampler failed: {res}"));
                    }
                    let img_info = VkDescriptorImageInfo {
                        sampler,
                        image_view: tex.view,
                        image_layout: VK_IMAGE_LAYOUT_SHADER_READ_ONLY_OPTIMAL,
                    };
                    let write = VkWriteDescriptorSet {
                        s_type: VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET,
                        p_next: ptr::null(),
                        dst_set: desc_set,
                        dst_binding: 0,
                        dst_array_element: 0,
                        descriptor_count: 1,
                        descriptor_type: VK_DESCRIPTOR_TYPE_COMBINED_IMAGE_SAMPLER,
                        p_image_info: (&img_info as *const VkDescriptorImageInfo).cast::<c_void>(),
                        p_buffer_info: ptr::null(),
                        p_texel_buffer_view: ptr::null(),
                    };
                    unsafe {
                        (self.update_descriptor_sets)(self.device, 1, &write, 0, ptr::null())
                    };
                }
                DescKind::None => unreachable!(),
            }
        }

        let vertex_buf =
            match self.upload_with_usage(&vertex_bytes_owned, VK_BUFFER_USAGE_VERTEX_BUFFER_BIT) {
                Ok(b) => b,
                Err(e) => {
                    cleanup_transient(self, sampler, uniform_buf, desc_pool);
                    return Err(e);
                }
            };

        Ok(Some(PreparedVulkanOp {
            desc_pool,
            desc_set,
            sampler,
            pipe_layout: cached.pipe_layout,
            pipeline: cached.pipeline,
            vertex_buf,
            uniform_buf,
            vertex_count,
        }))
    }

    fn destroy_prepared_op(&self, d: PreparedVulkanOp) {
        self.destroy_buffer(d.vertex_buf);
        if let Some(ubo) = d.uniform_buf {
            self.destroy_buffer(ubo);
        }
        unsafe {
            if d.desc_pool != 0 {
                (self.destroy_descriptor_pool)(self.device, d.desc_pool, ptr::null());
            }
            if d.sampler != 0
                && let Some(gfx) = self.graphics.as_ref()
            {
                (gfx.destroy_sampler)(self.device, d.sampler, ptr::null());
            }
        }
    }

    /// Waits for device idle and releases every swapchain, framebuffer, image
    /// view, render pass, synchronization object, and surface handle in reverse
    /// creation order (zero leaks).
    pub fn destroy_swapchain(&self, swapchain: VulkanSwapchain) {
        let Some(wsi) = self.wsi.as_ref() else {
            return;
        };
        unsafe {
            let _ = (wsi.device_wait_idle)(self.device);
            if swapchain.in_flight_fence != 0 {
                (wsi.destroy_fence)(self.device, swapchain.in_flight_fence, ptr::null());
            }
            if swapchain.render_finished != 0 {
                (wsi.destroy_semaphore)(self.device, swapchain.render_finished, ptr::null());
            }
            if swapchain.image_available != 0 {
                (wsi.destroy_semaphore)(self.device, swapchain.image_available, ptr::null());
            }
            if let Some(gfx) = self.graphics.as_ref() {
                for fb in swapchain.framebuffers {
                    (gfx.destroy_framebuffer)(self.device, fb, ptr::null());
                }
                for view in swapchain.image_views {
                    (gfx.destroy_image_view)(self.device, view, ptr::null());
                }
                if swapchain.render_pass != 0 {
                    (gfx.destroy_render_pass)(self.device, swapchain.render_pass, ptr::null());
                }
            }
            if swapchain.swapchain != 0 {
                (wsi.destroy_swapchain)(self.device, swapchain.swapchain, ptr::null());
            }
            if swapchain.surface != 0 {
                (wsi.destroy_surface)(self.instance, swapchain.surface, ptr::null());
            }
        }
    }
}

/// Persistent 2D RGBA8 texture residing in Vulkan device memory (`VkImage`).
pub struct VulkanTexture {
    image: VkImage,
    memory: VkDeviceMemory,
    view: VkImageView,
    width: u32,
    height: u32,
}

impl VulkanTexture {
    pub fn width(&self) -> u32 {
        self.width
    }

    pub fn height(&self) -> u32 {
        self.height
    }
}

/// One draw call submitted to [`VulkanContext::render_offscreen`].
pub struct OffscreenDraw<'a> {
    pub pipeline: &'a CompiledGraphicsPipeline,
    pub vertex_bytes: &'a [u8],
    pub vertex_count: u32,
    pub uniform_bytes: &'a [u8],
}

/// One textured 2D quad draw call submitted to [`VulkanContext`].
pub struct VulkanTextureDraw<'a> {
    pub texture: &'a VulkanTexture,
    pub min: [f32; 2],
    pub max: [f32; 2],
}

/// An ordered draw operation inside a Vulkan render pass.
pub enum VulkanFrameOp<'a> {
    Mesh(OffscreenDraw<'a>),
    Texture(VulkanTextureDraw<'a>),
}

struct PreparedVulkanOp {
    desc_pool: VkDescriptorPool,
    desc_set: VkDescriptorSet,
    sampler: VkSampler,
    pipe_layout: VkPipelineLayout,
    pipeline: VkPipeline,
    vertex_buf: VulkanBuffer,
    uniform_buf: Option<VulkanBuffer>,
    vertex_count: u32,
}

/// Emits minimal SPIR-V 1.3 vertex and fragment shaders for drawing a
/// 2-triangle textured quad (`location 0: vec2 pos`, `location 1: vec2 uv`,
/// `set 0 binding 0: combined image sampler`, `alpha = 1.0`).
pub fn textured_quad_spirv() -> (Vec<u32>, Vec<u32>) {
    fn inst(op: u16, operands: &[u32]) -> Vec<u32> {
        let mut w = Vec::with_capacity(1 + operands.len());
        w.push((((operands.len() + 1) as u32) << 16) | u32::from(op));
        w.extend_from_slice(operands);
        w
    }

    const MAGIC: u32 = 0x0723_0203;
    const VER_1_3: u32 = 0x0001_0300;
    const MAIN_W0: u32 = u32::from_le_bytes(*b"main");
    const MAIN_W1: u32 = 0;

    // Vertex shader.
    // IDs: 1=void, 2=fn_void, 3=f32, 4=v2f, 5=v4f, 6=i32, 7=gl_PerVertex_t,
    // 8=ptr_out_pv, 9=ptr_out_v4, 10=ptr_in_v2, 11=ptr_out_v2,
    // 12=c_i0, 13=c_f0, 14=c_f1,
    // 15=gl_PerVertex, 16=in_pos, 17=in_uv, 18=out_uv,
    // 19=main, 20=label, 21=p, 22=px, 23=py, 24=clip, 25=pos_ptr, 26=uv.
    let mut vs = vec![MAGIC, VER_1_3, 0, 27, 0];
    vs.extend(inst(17, &[1])); // OpCapability Shader
    vs.extend(inst(14, &[0, 1])); // OpMemoryModel Logical GLSL450
    vs.extend(inst(15, &[0, 19, MAIN_W0, MAIN_W1, 15, 16, 17, 18])); // OpEntryPoint Vertex
    vs.extend(inst(72, &[7, 0, 11, 0])); // OpMemberDecorate %7 0 BuiltIn Position
    vs.extend(inst(71, &[7, 2])); // OpDecorate %7 Block
    vs.extend(inst(71, &[16, 30, 0])); // OpDecorate %16 Location 0
    vs.extend(inst(71, &[17, 30, 1])); // OpDecorate %17 Location 1
    vs.extend(inst(71, &[18, 30, 0])); // OpDecorate %18 Location 0
    vs.extend(inst(19, &[1])); // OpTypeVoid
    vs.extend(inst(33, &[2, 1])); // OpTypeFunction %void
    vs.extend(inst(22, &[3, 32])); // OpTypeFloat 32
    vs.extend(inst(23, &[4, 3, 2])); // OpTypeVector %f32 2
    vs.extend(inst(23, &[5, 3, 4])); // OpTypeVector %f32 4
    vs.extend(inst(21, &[6, 32, 1])); // OpTypeInt 32 1
    vs.extend(inst(30, &[7, 5])); // OpTypeStruct %v4f
    vs.extend(inst(32, &[8, 3, 7])); // OpTypePointer Output %gl_PerVertex_t
    vs.extend(inst(32, &[9, 3, 5])); // OpTypePointer Output %v4f
    vs.extend(inst(32, &[10, 1, 4])); // OpTypePointer Input %v2f
    vs.extend(inst(32, &[11, 3, 4])); // OpTypePointer Output %v2f
    vs.extend(inst(43, &[6, 12, 0])); // OpConstant %i32 0
    vs.extend(inst(43, &[3, 13, 0.0f32.to_bits()])); // OpConstant %f32 0.0
    vs.extend(inst(43, &[3, 14, 1.0f32.to_bits()])); // OpConstant %f32 1.0
    vs.extend(inst(59, &[8, 15, 3])); // OpVariable Output %gl_PerVertex
    vs.extend(inst(59, &[10, 16, 1])); // OpVariable Input %in_pos
    vs.extend(inst(59, &[10, 17, 1])); // OpVariable Input %in_uv
    vs.extend(inst(59, &[11, 18, 3])); // OpVariable Output %out_uv
    vs.extend(inst(54, &[1, 19, 0, 2])); // OpFunction %main
    vs.extend(inst(248, &[20])); // OpLabel
    vs.extend(inst(61, &[4, 21, 16])); // %p = OpLoad %in_pos
    vs.extend(inst(81, &[3, 22, 21, 0])); // %px = OpCompositeExtract %p 0
    vs.extend(inst(81, &[3, 23, 21, 1])); // %py = OpCompositeExtract %p 1
    vs.extend(inst(80, &[5, 24, 22, 23, 13, 14])); // %clip = OpCompositeConstruct
    vs.extend(inst(65, &[9, 25, 15, 12])); // %pos_ptr = OpAccessChain %gl_PerVertex 0
    vs.extend(inst(62, &[25, 24])); // OpStore %pos_ptr %clip
    vs.extend(inst(61, &[4, 26, 17])); // %uv = OpLoad %in_uv
    vs.extend(inst(62, &[18, 26])); // OpStore %out_uv %uv
    vs.extend(inst(253, &[])); // OpReturn
    vs.extend(inst(56, &[])); // OpFunctionEnd

    // Fragment shader.
    // IDs: 1=void, 2=fn_void, 3=f32, 4=v2f, 5=v4f, 6=img_t, 7=samp_img_t,
    // 8=ptr_uc_si, 9=ptr_in_v2, 10=ptr_out_v4, 11=c_f1,
    // 12=tex_var, 13=in_uv, 14=out_color,
    // 15=main, 16=label, 17=si, 18=uv, 19=sample, 20=r, 21=g, 22=b, 23=rgba.
    let mut fs = vec![MAGIC, VER_1_3, 0, 24, 0];
    fs.extend(inst(17, &[1])); // OpCapability Shader
    fs.extend(inst(14, &[0, 1])); // OpMemoryModel Logical GLSL450
    fs.extend(inst(15, &[4, 15, MAIN_W0, MAIN_W1, 13, 14])); // OpEntryPoint Fragment
    fs.extend(inst(16, &[15, 7])); // OpExecutionMode %main OriginUpperLeft
    fs.extend(inst(71, &[12, 34, 0])); // OpDecorate %12 DescriptorSet 0
    fs.extend(inst(71, &[12, 33, 0])); // OpDecorate %12 Binding 0
    fs.extend(inst(71, &[13, 30, 0])); // OpDecorate %13 Location 0
    fs.extend(inst(71, &[14, 30, 0])); // OpDecorate %14 Location 0
    fs.extend(inst(19, &[1])); // OpTypeVoid
    fs.extend(inst(33, &[2, 1])); // OpTypeFunction %void
    fs.extend(inst(22, &[3, 32])); // OpTypeFloat 32
    fs.extend(inst(23, &[4, 3, 2])); // OpTypeVector %f32 2
    fs.extend(inst(23, &[5, 3, 4])); // OpTypeVector %f32 4
    fs.extend(inst(25, &[6, 3, 1, 0, 0, 0, 1, 0])); // OpTypeImage %f32 2D 0 0 0 1 Unknown
    fs.extend(inst(27, &[7, 6])); // OpTypeSampledImage %img_t
    fs.extend(inst(32, &[8, 0, 7])); // OpTypePointer UniformConstant %samp_img_t
    fs.extend(inst(32, &[9, 1, 4])); // OpTypePointer Input %v2f
    fs.extend(inst(32, &[10, 3, 5])); // OpTypePointer Output %v4f
    fs.extend(inst(43, &[3, 11, 1.0f32.to_bits()])); // OpConstant %f32 1.0
    fs.extend(inst(59, &[8, 12, 0])); // OpVariable UniformConstant %tex_var
    fs.extend(inst(59, &[9, 13, 1])); // OpVariable Input %in_uv
    fs.extend(inst(59, &[10, 14, 3])); // OpVariable Output %out_color
    fs.extend(inst(54, &[1, 15, 0, 2])); // OpFunction %main
    fs.extend(inst(248, &[16])); // OpLabel
    fs.extend(inst(61, &[7, 17, 12])); // %si = OpLoad %tex_var
    fs.extend(inst(61, &[4, 18, 13])); // %uv = OpLoad %in_uv
    fs.extend(inst(87, &[5, 19, 17, 18])); // %sample = OpImageSampleImplicitLod
    fs.extend(inst(81, &[3, 20, 19, 0])); // %r
    fs.extend(inst(81, &[3, 21, 19, 1])); // %g
    fs.extend(inst(81, &[3, 22, 19, 2])); // %b
    fs.extend(inst(80, &[5, 23, 20, 21, 22, 11])); // %rgba = (r, g, b, 1.0)
    fs.extend(inst(62, &[14, 23])); // OpStore %out_color %rgba
    fs.extend(inst(253, &[])); // OpReturn
    fs.extend(inst(56, &[])); // OpFunctionEnd

    (vs, fs)
}

/// Emits a minimal SPIR-V 1.3 compute shader (`LocalSize 16x16x1`) that reads a
/// GPU-resident `[h, w, 3]f32` storage buffer (`set 0 binding 0`) and writes
/// NaN-safe `[0.0, 1.0]`-clamped, CPU-matching quantized RGBA8 pixels directly
/// into a 2D `Rgba8` storage image (`set 0 binding 1`).
pub fn blit_rgb_f32_to_rgba8_spirv() -> Vec<u32> {
    fn inst(op: u16, operands: &[u32]) -> Vec<u32> {
        let mut w = Vec::with_capacity(1 + operands.len());
        w.push((((operands.len() + 1) as u32) << 16) | u32::from(op));
        w.extend_from_slice(operands);
        w
    }

    const MAGIC: u32 = 0x0723_0203;
    const VER_1_3: u32 = 0x0001_0300;
    const MAIN_W0: u32 = u32::from_le_bytes(*b"main");
    const MAIN_W1: u32 = 0;

    // Bound = 81 (IDs 1..=80).
    let mut cs = vec![MAGIC, VER_1_3, 0, 81, 0];
    cs.extend(inst(17, &[1])); // OpCapability Shader
    cs.extend(inst(17, &[50])); // OpCapability ImageQuery
    cs.extend(inst(14, &[0, 1])); // OpMemoryModel Logical GLSL450
    cs.extend(inst(15, &[5, 27, MAIN_W0, MAIN_W1, 26])); // OpEntryPoint GLCompute %main "main" %gl_gid
    cs.extend(inst(16, &[27, 17, 16, 16, 1])); // OpExecutionMode %main LocalSize 16 16 1

    // Decorations.
    cs.extend(inst(71, &[9, 6, 4])); // OpDecorate %runtime_arr ArrayStride 4
    cs.extend(inst(71, &[10, 2])); // OpDecorate %src_struct Block
    cs.extend(inst(72, &[10, 0, 35, 0])); // OpMemberDecorate %src_struct 0 Offset 0
    cs.extend(inst(72, &[10, 0, 24])); // OpMemberDecorate %src_struct 0 NonWritable
    cs.extend(inst(71, &[24, 34, 0])); // OpDecorate %src_var DescriptorSet 0
    cs.extend(inst(71, &[24, 33, 0])); // OpDecorate %src_var Binding 0
    cs.extend(inst(71, &[25, 34, 0])); // OpDecorate %dst_var DescriptorSet 0
    cs.extend(inst(71, &[25, 33, 1])); // OpDecorate %dst_var Binding 1
    cs.extend(inst(71, &[25, 25])); // OpDecorate %dst_var NonReadable
    cs.extend(inst(71, &[26, 11, 28])); // OpDecorate %gl_gid BuiltIn GlobalInvocationId

    // Types.
    cs.extend(inst(19, &[1])); // %1 = OpTypeVoid
    cs.extend(inst(33, &[2, 1])); // %2 = OpTypeFunction %void
    cs.extend(inst(22, &[3, 32])); // %3 = OpTypeFloat 32
    cs.extend(inst(21, &[4, 32, 0])); // %4 = OpTypeInt 32 0 (u32)
    cs.extend(inst(20, &[5])); // %5 = OpTypeBool
    cs.extend(inst(23, &[6, 4, 2])); // %6 = OpTypeVector %u32 2
    cs.extend(inst(23, &[7, 4, 3])); // %7 = OpTypeVector %u32 3
    cs.extend(inst(23, &[8, 3, 4])); // %8 = OpTypeVector %f32 4
    cs.extend(inst(29, &[9, 3])); // %9 = OpTypeRuntimeArray %f32
    cs.extend(inst(30, &[10, 9])); // %10 = OpTypeStruct %runtime_arr
    cs.extend(inst(32, &[11, 12, 10])); // %11 = OpTypePointer StorageBuffer %src_struct
    cs.extend(inst(32, &[12, 12, 3])); // %12 = OpTypePointer StorageBuffer %f32
    cs.extend(inst(25, &[13, 3, 1, 0, 0, 0, 2, 4])); // %13 = OpTypeImage %f32 2D 0 0 0 2 Rgba8
    cs.extend(inst(32, &[14, 0, 13])); // %14 = OpTypePointer UniformConstant %img_t
    cs.extend(inst(32, &[15, 1, 7])); // %15 = OpTypePointer Input %v3u

    // Constants.
    cs.extend(inst(43, &[4, 16, 0])); // %16 = 0u32
    cs.extend(inst(43, &[4, 17, 1])); // %17 = 1u32
    cs.extend(inst(43, &[4, 18, 2])); // %18 = 2u32
    cs.extend(inst(43, &[4, 19, 3])); // %19 = 3u32
    cs.extend(inst(43, &[3, 20, 0.0f32.to_bits()])); // %20 = 0.0f32
    cs.extend(inst(43, &[3, 21, 1.0f32.to_bits()])); // %21 = 1.0f32
    cs.extend(inst(43, &[3, 22, 255.0f32.to_bits()])); // %22 = 255.0f32
    cs.extend(inst(43, &[3, 23, 0.5f32.to_bits()])); // %23 = 0.5f32

    // Variables.
    cs.extend(inst(59, &[11, 24, 12])); // %24 = OpVariable StorageBuffer %src_var
    cs.extend(inst(59, &[14, 25, 0])); // %25 = OpVariable UniformConstant %dst_var
    cs.extend(inst(59, &[15, 26, 1])); // %26 = OpVariable Input %gl_gid

    // Function %main.
    cs.extend(inst(54, &[1, 27, 0, 2])); // OpFunction %main
    cs.extend(inst(248, &[28])); // OpLabel %entry
    cs.extend(inst(61, &[13, 31, 25])); // %31 = OpLoad %img_t %dst_var
    cs.extend(inst(104, &[6, 32, 31])); // %32 = OpImageQuerySize %v2u %img
    cs.extend(inst(61, &[7, 33, 26])); // %33 = OpLoad %v3u %gl_gid
    cs.extend(inst(81, &[4, 34, 33, 0])); // %34 = gx
    cs.extend(inst(81, &[4, 35, 33, 1])); // %35 = gy
    cs.extend(inst(81, &[4, 36, 32, 0])); // %36 = width
    cs.extend(inst(81, &[4, 37, 32, 1])); // %37 = height
    cs.extend(inst(176, &[5, 38, 34, 36])); // %38 = gx < width
    cs.extend(inst(176, &[5, 39, 35, 37])); // %39 = gy < height
    cs.extend(inst(167, &[5, 40, 38, 39])); // %40 = in_bounds
    cs.extend(inst(247, &[30, 0])); // OpSelectionMerge %merge None
    cs.extend(inst(250, &[40, 29, 30])); // OpBranchConditional %in_bounds %body %merge

    // %body.
    cs.extend(inst(248, &[29])); // OpLabel %body
    cs.extend(inst(132, &[4, 41, 35, 36])); // %41 = gy * width
    cs.extend(inst(128, &[4, 42, 41, 34])); // %42 = gy * width + gx
    cs.extend(inst(132, &[4, 43, 42, 19])); // %43 = base = idx * 3
    cs.extend(inst(128, &[4, 44, 43, 17])); // %44 = base + 1
    cs.extend(inst(128, &[4, 45, 43, 18])); // %45 = base + 2

    // Helper: load src[idx_id], NaN-safe clamp to [0, 1], quantize via floor(c*255+0.5)/255.
    let emit_channel = |cs: &mut Vec<u32>, idx_id: u32, start_id: u32| {
        let ptr_id = start_id;
        let raw_id = start_id + 1;
        let gt0_id = start_id + 2;
        let lt1_id = start_id + 3;
        let hi_id = start_id + 4;
        let cl_id = start_id + 5;
        let sc_id = start_id + 6;
        let ph_id = start_id + 7;
        let u_id = start_id + 8;
        let qf_id = start_id + 9;
        let q_id = start_id + 10;
        cs.extend(inst(65, &[12, ptr_id, 24, 16, idx_id])); // OpAccessChain
        cs.extend(inst(61, &[3, raw_id, ptr_id])); // OpLoad %f32
        cs.extend(inst(186, &[5, gt0_id, raw_id, 20])); // OpFOrdGreaterThan raw 0.0
        cs.extend(inst(184, &[5, lt1_id, raw_id, 21])); // OpFOrdLessThan raw 1.0
        cs.extend(inst(169, &[3, hi_id, lt1_id, raw_id, 21])); // OpSelect lt1 raw 1.0
        cs.extend(inst(169, &[3, cl_id, gt0_id, hi_id, 20])); // OpSelect gt0 hi 0.0
        cs.extend(inst(133, &[3, sc_id, cl_id, 22])); // OpFMul cl 255.0
        cs.extend(inst(129, &[3, ph_id, sc_id, 23])); // OpFAdd sc 0.5
        cs.extend(inst(109, &[4, u_id, ph_id])); // OpConvertFToU %u32
        cs.extend(inst(112, &[3, qf_id, u_id])); // OpConvertUToF %f32
        cs.extend(inst(136, &[3, q_id, qf_id, 22])); // OpFDiv qf 255.0
    };
    emit_channel(&mut cs, 43, 46); // R -> %56
    emit_channel(&mut cs, 44, 57); // G -> %67
    emit_channel(&mut cs, 45, 68); // B -> %78

    cs.extend(inst(80, &[8, 79, 56, 67, 78, 21])); // %79 = vec4(qr, qg, qb, 1.0)
    cs.extend(inst(80, &[6, 80, 34, 35])); // %80 = uvec2(gx, gy)
    cs.extend(inst(99, &[31, 80, 79])); // OpImageWrite %img %coord %rgba
    cs.extend(inst(249, &[30])); // OpBranch %merge

    // %merge.
    cs.extend(inst(248, &[30])); // OpLabel %merge
    cs.extend(inst(253, &[])); // OpReturn
    cs.extend(inst(56, &[])); // OpFunctionEnd

    cs
}

fn shader_type_vk_format(st: ShaderType) -> u32 {
    match st {
        ShaderType::F32 => VK_FORMAT_R32_SFLOAT,
        ShaderType::Vec2 => VK_FORMAT_R32G32_SFLOAT,
        ShaderType::Vec3 => VK_FORMAT_R32G32B32_SFLOAT,
        ShaderType::Vec4 => VK_FORMAT_R32G32B32A32_SFLOAT,
        ShaderType::I32 => VK_FORMAT_R32_SINT,
        ShaderType::U32 => VK_FORMAT_R32_UINT,
    }
}

impl Drop for VulkanContext {
    fn drop(&mut self) {
        {
            let mut pool = self.buffer_pool.borrow_mut();
            for entry in pool.ready.drain(..) {
                unsafe {
                    (self.destroy_buffer)(self.device, entry.buffer, ptr::null());
                    (self.free_memory)(self.device, entry.memory, ptr::null());
                }
            }
            pool.ready_bytes = 0;
        }
        if let Some(p) = self.blit_rgb_pipeline.take() {
            self.destroy_pipeline(p);
        }
        for (_, cached) in self.graphics_pipelines.drain() {
            unsafe {
                if cached.pipeline != 0 {
                    (self.destroy_pipeline)(self.device, cached.pipeline, ptr::null());
                }
                if cached.pipe_layout != 0 {
                    (self.destroy_pipeline_layout)(self.device, cached.pipe_layout, ptr::null());
                }
                if cached.desc_layout != 0 {
                    (self.destroy_descriptor_set_layout)(
                        self.device,
                        cached.desc_layout,
                        ptr::null(),
                    );
                }
            }
        }
        unsafe {
            (self.destroy_command_pool)(self.device, self.command_pool, ptr::null());
            (self.destroy_device)(self.device, ptr::null());
            (self.destroy_instance)(self.instance, ptr::null());
        }
    }
}

#[cfg(test)]
mod tests {
    use std::collections::HashMap;

    use super::super::spirv::{
        CompiledGraphicsPipeline, GraphicsPipelineSpec, ShaderField, ShaderType,
    };
    use super::{VK_FORMAT_B8G8R8A8_UNORM, VK_FORMAT_R8G8B8A8_UNORM, VulkanGraphicsPipelineKey};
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

    fn sample_pipeline() -> CompiledGraphicsPipeline {
        CompiledGraphicsPipeline {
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
            vertex_words: vec![0x0723_0203, 0x0001_0300, 1],
            fragment_words: vec![0x0723_0203, 0x0001_0300, 2],
        }
    }

    #[test]
    fn vulkan_graphics_pipeline_key_distinguishes_all_pipeline_inputs() {
        let base = sample_pipeline();
        let k_base = VulkanGraphicsPipelineKey::from_mesh_pipeline(
            &base,
            VK_FORMAT_R8G8B8A8_UNORM,
            640,
            480,
        );
        assert_eq!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &base,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                480
            )
        );

        // Different color format (RGBA8 offscreen vs BGRA8 swapchain).
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &base,
                VK_FORMAT_B8G8R8A8_UNORM,
                640,
                480
            )
        );

        // Different viewport dimensions.
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &base,
                VK_FORMAT_R8G8B8A8_UNORM,
                800,
                480
            )
        );
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &base,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                600
            )
        );

        // Different vertex SPIR-V words.
        let mut diff_vs = base.clone();
        diff_vs.vertex_words.push(42);
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &diff_vs,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                480
            )
        );

        // Different fragment SPIR-V words.
        let mut diff_fs = base.clone();
        diff_fs.fragment_words.push(99);
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &diff_fs,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                480
            )
        );

        // Different vertex stride.
        let mut diff_stride = base.clone();
        diff_stride.spec.vertex_stride = 24;
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &diff_stride,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                480
            )
        );

        // Different vertex attribute format.
        let mut diff_ty = base.clone();
        diff_ty.spec.vertex_fields[1].ty = ShaderType::Vec4;
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &diff_ty,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                480
            )
        );

        // Different descriptor layout (None vs Uniform).
        let mut with_ubo = base.clone();
        with_ubo.spec.uniform_fields.push(ShaderField {
            name: "scale".to_string(),
            ty: ShaderType::F32,
            location: 0,
            offset: 0,
        });
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &with_ubo,
                VK_FORMAT_R8G8B8A8_UNORM,
                640,
                480
            )
        );

        // Textured quad key differs from mesh key.
        assert_ne!(
            k_base,
            VulkanGraphicsPipelineKey::for_textured_quad(VK_FORMAT_R8G8B8A8_UNORM, 640, 480)
        );
    }

    #[test]
    fn vulkan_graphics_pipeline_cache_reuses_entries_across_frames() {
        fn lookup(
            cache: &mut HashMap<VulkanGraphicsPipelineKey, usize>,
            compiles: &mut usize,
            key: VulkanGraphicsPipelineKey,
        ) -> usize {
            *cache.entry(key).or_insert_with(|| {
                *compiles += 1;
                *compiles
            })
        }

        let pipe = sample_pipeline();
        let mut cache: HashMap<VulkanGraphicsPipelineKey, usize> = HashMap::new();
        let mut compiles = 0usize;

        let mesh_id = lookup(
            &mut cache,
            &mut compiles,
            VulkanGraphicsPipelineKey::from_mesh_pipeline(
                &pipe,
                VK_FORMAT_B8G8R8A8_UNORM,
                800,
                600,
            ),
        );
        let quad_id = lookup(
            &mut cache,
            &mut compiles,
            VulkanGraphicsPipelineKey::for_textured_quad(VK_FORMAT_B8G8R8A8_UNORM, 800, 600),
        );
        assert_eq!(compiles, 2);
        assert_ne!(mesh_id, quad_id);

        for _ in 0..10 {
            assert_eq!(
                lookup(
                    &mut cache,
                    &mut compiles,
                    VulkanGraphicsPipelineKey::from_mesh_pipeline(
                        &pipe,
                        VK_FORMAT_B8G8R8A8_UNORM,
                        800,
                        600,
                    ),
                ),
                mesh_id
            );
            assert_eq!(
                lookup(
                    &mut cache,
                    &mut compiles,
                    VulkanGraphicsPipelineKey::for_textured_quad(
                        VK_FORMAT_B8G8R8A8_UNORM,
                        800,
                        600,
                    ),
                ),
                quad_id
            );
        }
        assert_eq!(compiles, 2);
    }
}
