//! Standalone native GPU compute runtime in scalar IR.
//!
//! Dispatches `with device(gpu)` and `std.gpu` persistent `Buffer[T]` directly
//! to the host machine's native GPU API in-process with zero external crate
//! dependencies and no `smith run` driver process:
//!
//! - **macOS**: dynamically loads `Metal.framework` and `libobjc.A.dylib` via
//!   `dlopen`/`dlsym`, allocating buffers in `MTLResourceStorageModeShared`.
//! - **Linux / Windows**: dynamically loads `libvulkan.so.1` (`dlopen`) or
//!   `vulkan-1.dll` (`LoadLibraryA`) and dispatches embedded SPIR-V 1.3 compute
//!   shaders via Vulkan 1.1.
//! - **Explicit CPU mode (`with gpu.cpu()`)**: increments a process-wide CPU
//!   mode depth counter in the static 16-byte `gpu_state` cell so all GPU ops
//!   return `0` (CPU path) without loading Metal/Vulkan or aborting.
//! - **Missing GPU device (unhandled `<Gpu>`)**: when `gpu_cpu_depth == 0` and
//!   no Metal/Vulkan device is available (or `SMITH_GPU_DISABLE=1`), prints a
//!   clear error to stderr naming the missing GPU and suggesting `with gpu.cpu()`
//!   and exits with status `1`.

use super::{Binary, Bits, Builder, Compare, Function, Op, Raw, Stream, System, Type, Value};

/// GPU binding mode flags shared between scalar IR runtime helpers and the host runtime.
pub const BINDING_RESIDENT: u32 = 1;
pub const BINDING_RESIDENT_OFFSET: u32 = 2;

/// GPU output mode flags shared between scalar IR runtime helpers and the host runtime.
pub const OUT_RESIDENT: u32 = 1;
pub const OUT_WORKSPACE: u32 = 2;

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

const ADDR: Type = Type::Address;
const U64: Type = Type::Int(Bits::B64);
const U32: Type = Type::Int(Bits::B32);
const U8: Type = Type::Int(Bits::B8);

// GpuCtx layout (69632 bytes allocated once via System::Allocate).
// Offset 0 holds status: 0 = uninit, 1 = Metal, 2 = Vulkan, 3 = unavailable.
const CTX_SIZE: u64 = 69632;

// Metal fields in GpuCtx.
const OFF_MTL_SIMDGROUP: u64 = 8;
const OFF_MTL_DEVICE: u64 = 16;
const OFF_MTL_QUEUE: u64 = 24;
const OFF_OBJC_GET_CLASS: u64 = 32;
const OFF_SEL_REGISTER: u64 = 40;
const OFF_OBJC_MSG_SEND: u64 = 48;
const OFF_AUTORELEASE_PUSH: u64 = 56;
const OFF_AUTORELEASE_POP: u64 = 64;
const OFF_SEL_NEW_BUF_LEN: u64 = 80;
const OFF_SEL_CONTENTS: u64 = 88;
const OFF_SEL_RELEASE: u64 = 96;
const OFF_SEL_ALLOC: u64 = 104;
const OFF_SEL_INIT_BYTES: u64 = 112;
const OFF_SEL_NEW_LIB: u64 = 120;
const OFF_SEL_NEW_FN: u64 = 128;
const OFF_SEL_NEW_PSO: u64 = 136;
const OFF_SEL_CMD_BUF: u64 = 144;
const OFF_SEL_COMP_ENC: u64 = 152;
const OFF_SEL_SET_PSO: u64 = 160;
const OFF_SEL_SET_BUF: u64 = 168;
const OFF_SEL_DISPATCH: u64 = 176;
const OFF_SEL_END_ENC: u64 = 184;
const OFF_SEL_COMMIT: u64 = 192;
const OFF_SEL_WAIT: u64 = 200;
const OFF_CLS_NSSTRING: u64 = 208;
const OFF_SEL_LOC_DESC: u64 = 216;
const OFF_SEL_UTF8_STR: u64 = 224;
const OFF_SEL_STATUS: u64 = 232;
const OFF_SEL_ERROR: u64 = 240;
const OFF_SEL_LENGTH: u64 = 248;

// Metal runtime diagnostic error codes passed to `fail_metal`.
const MTL_ERR_SHADER_COMPILE: u64 = 1;
const MTL_ERR_ENTRY_NOT_FOUND: u64 = 2;
const MTL_ERR_PIPELINE_CREATE: u64 = 3;
const MTL_ERR_BUFFER_ALLOC: u64 = 4;
const MTL_ERR_BUFFER_CONTENTS: u64 = 5;
const MTL_ERR_BUFFER_BOUNDS: u64 = 6;
const MTL_ERR_CMD_BUF: u64 = 7;
const MTL_ERR_ENCODER: u64 = 8;
const MTL_ERR_CMD_EXEC: u64 = 9;
const MTL_CMD_BUF_STATUS_ERROR: u64 = 5;

// Vulkan fields in GpuCtx.
const OFF_VK_INSTANCE: u64 = 256;
const OFF_VK_PHYS_DEV: u64 = 264;
const OFF_VK_DEVICE: u64 = 272;
const OFF_VK_QUEUE: u64 = 280;
const OFF_VK_CMD_POOL: u64 = 288;
const OFF_VK_QUEUE_FAMILY: u64 = 296;
const OFF_VK_MEM_TYPE_COUNT: u64 = 304;
const OFF_VK_MEM_TYPE_FLAGS: u64 = 312; // 32 * 4 = 128 bytes (312..440)
const OFF_VK_CREATE_BUFFER: u64 = 440;
const OFF_VK_DESTROY_BUFFER: u64 = 448;
const OFF_VK_GET_BUF_MEM_REQ: u64 = 456;
const OFF_VK_ALLOC_MEM: u64 = 464;
const OFF_VK_FREE_MEM: u64 = 472;
const OFF_VK_BIND_BUF_MEM: u64 = 480;
const OFF_VK_MAP_MEM: u64 = 488;
const OFF_VK_UNMAP_MEM: u64 = 496;
const OFF_VK_CREATE_SHADER: u64 = 504;
const OFF_VK_DESTROY_SHADER: u64 = 512;
const OFF_VK_CREATE_DS_LAYOUT: u64 = 520;
const OFF_VK_CREATE_PIPE_LAYOUT: u64 = 528;
const OFF_VK_CREATE_COMP_PIPE: u64 = 536;
const OFF_VK_CREATE_DESC_POOL: u64 = 544;
const OFF_VK_DESTROY_DESC_POOL: u64 = 552;
const OFF_VK_ALLOC_DESC_SETS: u64 = 560;
const OFF_VK_UPDATE_DESC_SETS: u64 = 568;
const OFF_VK_ALLOC_CMD_BUFS: u64 = 576;
const OFF_VK_FREE_CMD_BUFS: u64 = 584;
const OFF_VK_BEGIN_CMD_BUF: u64 = 592;
const OFF_VK_END_CMD_BUF: u64 = 600;
const OFF_VK_CMD_BIND_PIPE: u64 = 608;
const OFF_VK_CMD_BIND_DS: u64 = 616;
const OFF_VK_CMD_DISPATCH: u64 = 624;
const OFF_VK_QUEUE_SUBMIT: u64 = 632;
const OFF_VK_QUEUE_WAIT_IDLE: u64 = 640;

// Metal command-buffer batching & buffer-pool metadata in GpuCtx (648..712, before OFF_PIPE_TABLE = 1024).
const OFF_SEL_RETAIN: u64 = 648;
const OFF_MTL_BATCH_CMD: u64 = 656;
const OFF_MTL_BATCH_ENC: u64 = 664;
const OFF_MTL_BATCH_COUNT: u64 = 672;
const OFF_MTL_POOL_COUNT: u64 = 680;
const OFF_MTL_PEND_COUNT: u64 = 688;
const OFF_MTL_SHARED_LIB: u64 = 696;
const OFF_SEL_SET_BYTES: u64 = 704;
// Metal IOSurface GPU-to-GPU blit metadata in GpuCtx (712..896, before OFF_PIPE_TABLE = 1024).
const OFF_MTL_BLIT_INIT: u64 = 712; // 0 = uninit, 1 = ready, 2 = unavailable
const OFF_MTL_BLIT_PSO: u64 = 720;
const OFF_IOSURF_CREATE: u64 = 728;
const OFF_IOSURF_GET_ID: u64 = 736;
const OFF_IOSURF_K_WIDTH: u64 = 744;
const OFF_IOSURF_K_HEIGHT: u64 = 752;
const OFF_IOSURF_K_BPE: u64 = 760;
const OFF_IOSURF_K_BPR: u64 = 768;
const OFF_IOSURF_K_ALLOC: u64 = 776;
const OFF_IOSURF_K_GLOBAL: u64 = 784;
const OFF_CF_DICT_CREATE: u64 = 792;
const OFF_CF_NUM_CREATE: u64 = 800;
const OFF_CF_RELEASE: u64 = 808;
const OFF_CF_BOOL_TRUE: u64 = 816;
const OFF_CF_KEY_CBS: u64 = 824;
const OFF_CF_VAL_CBS: u64 = 832;
const OFF_CLS_MTL_TEX_DESC: u64 = 840;
const OFF_SEL_TEX2D_DESC: u64 = 848;
const OFF_SEL_SET_USAGE: u64 = 856;
const OFF_SEL_SET_STORAGE: u64 = 864;
const OFF_SEL_NEW_TEX_IOSURF: u64 = 872;
const OFF_SEL_SET_TEX: u64 = 880;
const OFF_MTL_TEX_CACHE_NEXT: u64 = 888;
const OFF_MTL_POOL_BYTES: u64 = 896;
const OFF_VK_POOL_COUNT: u64 = 904;
const OFF_VK_POOL_BYTES: u64 = 912;
const OFF_SEL_WAIT_SCHED: u64 = 920;
const OFF_MTL_INFLIGHT_CMD: u64 = 928;
const MTL_BATCH_MAX: u64 = 256;
const MTL_SET_BYTES_MAX: u64 = 4096;
const GPU_POOL_MIN_CLASS: u64 = 256;
const GPU_POOL_MAX_BYTES: u64 = 256 * 1024 * 1024;

// Pipeline cache table: 256 entries * 80 bytes = 20480 bytes (1024..21504).
const OFF_PIPE_TABLE: u64 = 1024;
const PIPE_CAP: u64 = 256;
const PIPE_STRIDE: u64 = 80;
// Entry layout: +0 valid, +8 kid, +16 h0 (pso/VkPipeline), +24 h1 (VkPipelineLayout),
// +32 h2 (VkDescriptorSetLayout), +40 binding_count, +48 dx(u32), +52 dy(u32),
// +56 dz(u32), +60 lx(u32), +64 ly(u32), +68 lz(u32).

// Vulkan buffer table: 1024 entries * 32 bytes = 32768 bytes (22528..55296).
const OFF_BUF_TABLE: u64 = 22528;
const BUF_CAP: u64 = 1024;
const BUF_STRIDE: u64 = 32;
// Entry layout: +0 in_use, +8 vk_buf, +16 vk_mem, +24 alloc_len.

// Metal buffer recycling pools (55296..63488, within CTX_SIZE = 69632).
// Each entry is 16 bytes: +0 mtl_buffer_ptr (u64), +8 alloc_len (u64).
// `OFF_MTL_POOL` is kept in LRU-to-MRU order (index 0 is oldest).
const OFF_MTL_POOL: u64 = 55296;
const MTL_POOL_CAP: u64 = 128; // 128 * 16 = 2048 bytes (55296..57344)
const OFF_MTL_PEND: u64 = 57344;
const MTL_PEND_CAP: u64 = 384; // 384 * 16 = 6144 bytes (57344..63488)
const MTL_POOL_STRIDE: u64 = 16;

// Vulkan buffer recycling pool (55296..58368; mutually exclusive with Metal pools).
// Each entry is 24 bytes: +0 vk_buf (u64), +8 vk_mem (u64), +16 alloc_len (u64).
// Kept in LRU-to-MRU order (index 0 is oldest).
const OFF_VK_POOL: u64 = 55296;
const VK_POOL_CAP: u64 = 128; // 128 * 24 = 3072 bytes (55296..58368)
const VK_POOL_STRIDE: u64 = 24;

// Metal double-buffered IOSurface-backed texture cache:
// 32 entries * 72 bytes = 2304 bytes (63488..65792, within CTX_SIZE = 69632).
// Entry layout:
//   +0  tex_id (u64)
//   +8  width (u32), +12 height (u32)
//   +16 next_slot (u64: 0 or 1, ping-pong toggle)
//   +24 slot 0: +0 iosurface_ref (u64), +8 mtl_texture (u64), +16 iosurface_id (u32)
//   +48 slot 1: +0 iosurface_ref (u64), +8 mtl_texture (u64), +16 iosurface_id (u32)
const OFF_MTL_TEX_CACHE: u64 = 63488;
const MTL_TEX_CACHE_CAP: u64 = 32;
const MTL_TEX_CACHE_STRIDE: u64 = 72;
const MTL_TEX_SUBSLOT_BASE: u64 = 24;
const MTL_TEX_SUBSLOT_STRIDE: u64 = 24;

fn frame(b: &mut Builder, bytes: u64) -> Value {
    b.emit(Op::Frame { bytes }, &[ADDR])[0]
}

fn raw(b: &mut Builder, call: Raw, args: Vec<Value>) -> Value {
    let ty = if matches!(call, Raw::GpuState) {
        ADDR
    } else {
        U64
    };
    b.emit(
        Op::System {
            call: System::Raw(call),
            args,
        },
        &[ty],
    )[0]
}

fn at_off(b: &mut Builder, base: Value, off: u64) -> Value {
    if off == 0 {
        base
    } else {
        let o = b.int(Bits::B64, off);
        b.binary(Binary::Add, base, o)
    }
}

fn null_addr(b: &mut Builder) -> Value {
    b.emit(Op::Constant(super::Constant::Null), &[ADDR])[0]
}

fn load_off(b: &mut Builder, ty: Type, base: Value, off: u64) -> Value {
    let a = at_off(b, base, off);
    b.load(ty, a)
}

fn store_off(b: &mut Builder, base: Value, off: u64, val: Value) {
    let a = at_off(b, base, off);
    b.store(a, val);
}

fn idx_addr(b: &mut Builder, base: Value, idx: Value, stride: Value) -> Value {
    let off = b.binary(Binary::Mul, idx, stride);
    b.binary(Binary::Add, base, off)
}

fn store_bytes(b: &mut Builder, base: Value, bytes: &[u8]) {
    let mut i = 0;
    while i + 8 <= bytes.len() {
        let word = u64::from_le_bytes(bytes[i..i + 8].try_into().unwrap());
        let addr = at_off(b, base, i as u64);
        let v = b.int(Bits::B64, word);
        b.store(addr, v);
        i += 8;
    }
    if i + 4 <= bytes.len() {
        let word = u32::from_le_bytes(bytes[i..i + 4].try_into().unwrap());
        let addr = at_off(b, base, i as u64);
        let v = b.int(Bits::B32, u64::from(word));
        b.store(addr, v);
        i += 4;
    }
    while i < bytes.len() {
        let addr = at_off(b, base, i as u64);
        let v = b.int(Bits::B8, u64::from(bytes[i]));
        b.store(addr, v);
        i += 1;
    }
}

fn zero_mem(b: &mut Builder, base: Value, bytes: u64) {
    let z = b.int(Bits::B64, 0);
    let mut off = 0;
    while off + 8 <= bytes {
        let a = at_off(b, base, off);
        b.store(a, z);
        off += 8;
    }
    let z8 = b.int(Bits::B8, 0);
    while off < bytes {
        let a = at_off(b, base, off);
        b.store(a, z8);
        off += 1;
    }
}

fn branch(
    b: &mut Builder,
    cond: Value,
    then_blk: usize,
    then_args: Vec<Value>,
    else_blk: usize,
    else_args: Vec<Value>,
) {
    b.switch(cond, vec![(else_blk, else_args), (then_blk, then_args)]);
}

/// Calls C function `fn_ptr` with `args` (up to 8 `u64`/`ADDR` values) using a
/// caller-provided 64-byte stack buffer `arg_buf`.
fn call_c(b: &mut Builder, arg_buf: Value, fn_ptr: Value, args: &[Value]) -> Value {
    for (i, &arg) in args.iter().enumerate() {
        let slot = at_off(b, arg_buf, (i as u64) * 8);
        b.store(slot, arg);
    }
    raw(b, Raw::GpuCallC, vec![fn_ptr, arg_buf])
}

/// Converts a `u64` pointer returned from a C call into a scalar `ADDR` via an
/// 8-byte stack scratch slot.
fn u64_to_addr(b: &mut Builder, scratch: Value, val: Value) -> Value {
    b.store(scratch, val);
    b.load(ADDR, scratch)
}

/// Converts a scalar `ADDR` into a zero-extended `u64` via an 8-byte stack
/// scratch slot, zeroing the slot first so 32-bit targets (Wasm32) never read
/// uninitialized upper bytes.
fn addr_to_u64(b: &mut Builder, scratch: Value, addr: Value) -> Value {
    let zero64 = b.int(Bits::B64, 0);
    b.store(scratch, zero64);
    b.store(scratch, addr);
    b.load(U64, scratch)
}

/// Stores a NUL-terminated C string into `str_buf` and resolves a symbol via `dlsym`.
fn dlsym_str(b: &mut Builder, lib: Value, str_buf: Value, name: &[u8]) -> Value {
    store_bytes(b, str_buf, name);
    raw(b, Raw::GpuDlSym, vec![lib, str_buf])
}

/// Stores a NUL-terminated C string into `str_buf` and calls `sel_registerName(name)`.
fn reg_sel(
    b: &mut Builder,
    arg_buf: Value,
    sel_reg_fn: Value,
    str_buf: Value,
    name: &[u8],
) -> Value {
    store_bytes(b, str_buf, name);
    call_c(b, arg_buf, sel_reg_fn, &[str_buf])
}

/// Loads a Vulkan instance or device function via `vkGetInstanceProcAddr` / `vkGetDeviceProcAddr`.
fn vk_proc(
    b: &mut Builder,
    arg_buf: Value,
    get_proc: Value,
    owner: Value,
    str_buf: Value,
    name: &[u8],
) -> Value {
    store_bytes(b, str_buf, name);
    call_c(b, arg_buf, get_proc, &[owner, str_buf])
}

/// Rounds `byte_len` up to the smallest power-of-two size class >= `GPU_POOL_MIN_CLASS`
/// (256 bytes), returning `byte_len` verbatim if it exceeds `1 << 62`.
fn emit_size_class(b: &mut Builder, byte_len: Value) -> Value {
    let min_cls = b.int(Bits::B64, GPU_POOL_MIN_CLASS);
    let max_pow2 = b.int(Bits::B64, 1u64 << 62);
    let one64 = b.int(Bits::B64, 1);
    let (sc_loop, sc_p) = b.block(&[U64]);
    let [cap] = sc_p[..] else { unreachable!() };
    let (sc_step, _) = b.block(&[]);
    let (sc_done, _) = b.block(&[]);
    b.jump(sc_loop, vec![min_cls]);

    b.at(sc_loop);
    let too_small = b.compare(Compare::LessU, cap, byte_len);
    let can_double = b.compare(Compare::LessU, cap, max_pow2);
    let keep_going = b.binary(Binary::And, too_small, can_double);
    branch(b, keep_going, sc_step, vec![], sc_done, vec![]);

    b.at(sc_step);
    let doubled = b.binary(Binary::ShiftLeft, cap, one64);
    b.jump(sc_loop, vec![doubled]);

    b.at(sc_done);
    let still_small = b.compare(Compare::LessU, cap, byte_len);
    b.choose(still_small, byte_len, cap)
}

/// Pushes `(handle, buf_len)` into the bounded LRU-ordered Metal ready pool
/// (`OFF_MTL_POOL`), evicting oldest entries via `[buf release]` when either
/// `MTL_POOL_CAP` or `GPU_POOL_MAX_BYTES` would be exceeded, then jumps to `next_blk`.
fn emit_mtl_pool_push(
    b: &mut Builder,
    ctx: Value,
    arg_buf: Value,
    msg_send: Value,
    handle: Value,
    buf_len: Value,
    next_blk: usize,
) {
    let zero64 = b.int(Bits::B64, 0);
    let one64 = b.int(Bits::B64, 1);
    let max_bytes = b.int(Bits::B64, GPU_POOL_MAX_BYTES);
    let pool_cap = b.int(Bits::B64, MTL_POOL_CAP);
    let stride16 = b.int(Bits::B64, MTL_POOL_STRIDE);
    let pool_base = at_off(b, ctx, OFF_MTL_POOL);
    let sel_rel = load_off(b, U64, ctx, OFF_SEL_RELEASE);

    let too_big = b.compare(Compare::LessU, max_bytes, buf_len);
    let (rel_in_blk, _) = b.block(&[]);
    let (evict_chk, _) = b.block(&[]);
    let (evict_need_chk, _) = b.block(&[]);
    let (evict_do, _) = b.block(&[]);
    let (shift_loop, sp) = b.block(&[U64]);
    let [si] = sp[..] else { unreachable!() };
    let (shift_body, _) = b.block(&[]);
    let (push_blk, _) = b.block(&[]);

    branch(b, too_big, rel_in_blk, vec![], evict_chk, vec![]);

    b.at(rel_in_blk);
    let _ = call_c(b, arg_buf, msg_send, &[handle, sel_rel]);
    b.jump(next_blk, vec![]);

    b.at(evict_chk);
    let cnt = load_off(b, U64, ctx, OFF_MTL_POOL_COUNT);
    let is_empty = b.compare(Compare::Equal, cnt, zero64);
    branch(b, is_empty, push_blk, vec![], evict_need_chk, vec![]);

    b.at(evict_need_chk);
    let pbytes = load_off(b, U64, ctx, OFF_MTL_POOL_BYTES);
    let new_bytes = b.binary(Binary::Add, pbytes, buf_len);
    let over_bytes = b.compare(Compare::LessU, max_bytes, new_bytes);
    let under_cnt = b.compare(Compare::LessU, cnt, pool_cap);
    let (chk_cnt, _) = b.block(&[]);
    branch(b, over_bytes, evict_do, vec![], chk_cnt, vec![]);

    b.at(chk_cnt);
    branch(b, under_cnt, push_blk, vec![], evict_do, vec![]);

    b.at(evict_do);
    let ev_h = b.load(U64, pool_base);
    let ev_len = load_off(b, U64, pool_base, 8);
    let _ = call_c(b, arg_buf, msg_send, &[ev_h, sel_rel]);
    let rem_bytes = b.binary(Binary::Sub, pbytes, ev_len);
    store_off(b, ctx, OFF_MTL_POOL_BYTES, rem_bytes);
    let new_cnt = b.binary(Binary::Sub, cnt, one64);
    store_off(b, ctx, OFF_MTL_POOL_COUNT, new_cnt);
    b.jump(shift_loop, vec![zero64]);

    b.at(shift_loop);
    let s_more = b.compare(Compare::LessU, si, new_cnt);
    branch(b, s_more, shift_body, vec![], evict_chk, vec![]);

    b.at(shift_body);
    let next_si = b.binary(Binary::Add, si, one64);
    let src_ent = idx_addr(b, pool_base, next_si, stride16);
    let dst_ent = idx_addr(b, pool_base, si, stride16);
    let sh = b.load(U64, src_ent);
    let sl = load_off(b, U64, src_ent, 8);
    b.store(dst_ent, sh);
    store_off(b, dst_ent, 8, sl);
    b.jump(shift_loop, vec![next_si]);

    b.at(push_blk);
    let p_cnt = load_off(b, U64, ctx, OFF_MTL_POOL_COUNT);
    let p_bytes = load_off(b, U64, ctx, OFF_MTL_POOL_BYTES);
    let dst = idx_addr(b, pool_base, p_cnt, stride16);
    b.store(dst, handle);
    store_off(b, dst, 8, buf_len);
    let next_pcnt = b.binary(Binary::Add, p_cnt, one64);
    let next_pbytes = b.binary(Binary::Add, p_bytes, buf_len);
    store_off(b, ctx, OFF_MTL_POOL_COUNT, next_pcnt);
    store_off(b, ctx, OFF_MTL_POOL_BYTES, next_pbytes);
    b.jump(next_blk, vec![]);
}

/// Pushes `(vk_buf, vk_mem, alloc_len)` into the bounded LRU-ordered Vulkan
/// ready pool (`OFF_VK_POOL`), evicting oldest entries via
/// `vkDestroyBuffer` + `vkFreeMemory` when either `VK_POOL_CAP` or
/// `GPU_POOL_MAX_BYTES` would be exceeded, then jumps to `next_blk`.
fn emit_vk_pool_push(
    b: &mut Builder,
    ctx: Value,
    arg_buf: Value,
    vk_buf: Value,
    vk_mem: Value,
    alloc_len: Value,
    next_blk: usize,
) {
    let zero64 = b.int(Bits::B64, 0);
    let one64 = b.int(Bits::B64, 1);
    let max_bytes = b.int(Bits::B64, GPU_POOL_MAX_BYTES);
    let pool_cap = b.int(Bits::B64, VK_POOL_CAP);
    let stride24 = b.int(Bits::B64, VK_POOL_STRIDE);
    let pool_base = at_off(b, ctx, OFF_VK_POOL);
    let vk_dev = load_off(b, U64, ctx, OFF_VK_DEVICE);
    let vk_destroy_buf = load_off(b, U64, ctx, OFF_VK_DESTROY_BUFFER);
    let vk_free_mem = load_off(b, U64, ctx, OFF_VK_FREE_MEM);

    let too_big = b.compare(Compare::LessU, max_bytes, alloc_len);
    let (rel_in_blk, _) = b.block(&[]);
    let (evict_chk, _) = b.block(&[]);
    let (evict_need_chk, _) = b.block(&[]);
    let (evict_do, _) = b.block(&[]);
    let (shift_loop, sp) = b.block(&[U64]);
    let [si] = sp[..] else { unreachable!() };
    let (shift_body, _) = b.block(&[]);
    let (push_blk, _) = b.block(&[]);

    branch(b, too_big, rel_in_blk, vec![], evict_chk, vec![]);

    b.at(rel_in_blk);
    let _ = call_c(b, arg_buf, vk_destroy_buf, &[vk_dev, vk_buf, zero64]);
    let _ = call_c(b, arg_buf, vk_free_mem, &[vk_dev, vk_mem, zero64]);
    b.jump(next_blk, vec![]);

    b.at(evict_chk);
    let cnt = load_off(b, U64, ctx, OFF_VK_POOL_COUNT);
    let is_empty = b.compare(Compare::Equal, cnt, zero64);
    branch(b, is_empty, push_blk, vec![], evict_need_chk, vec![]);

    b.at(evict_need_chk);
    let pbytes = load_off(b, U64, ctx, OFF_VK_POOL_BYTES);
    let new_bytes = b.binary(Binary::Add, pbytes, alloc_len);
    let over_bytes = b.compare(Compare::LessU, max_bytes, new_bytes);
    let under_cnt = b.compare(Compare::LessU, cnt, pool_cap);
    let (chk_cnt, _) = b.block(&[]);
    branch(b, over_bytes, evict_do, vec![], chk_cnt, vec![]);

    b.at(chk_cnt);
    branch(b, under_cnt, push_blk, vec![], evict_do, vec![]);

    b.at(evict_do);
    let ev_buf = b.load(U64, pool_base);
    let ev_mem = load_off(b, U64, pool_base, 8);
    let ev_len = load_off(b, U64, pool_base, 16);
    let _ = call_c(b, arg_buf, vk_destroy_buf, &[vk_dev, ev_buf, zero64]);
    let _ = call_c(b, arg_buf, vk_free_mem, &[vk_dev, ev_mem, zero64]);
    let rem_bytes = b.binary(Binary::Sub, pbytes, ev_len);
    store_off(b, ctx, OFF_VK_POOL_BYTES, rem_bytes);
    let new_cnt = b.binary(Binary::Sub, cnt, one64);
    store_off(b, ctx, OFF_VK_POOL_COUNT, new_cnt);
    b.jump(shift_loop, vec![zero64]);

    b.at(shift_loop);
    let s_more = b.compare(Compare::LessU, si, new_cnt);
    branch(b, s_more, shift_body, vec![], evict_chk, vec![]);

    b.at(shift_body);
    let next_si = b.binary(Binary::Add, si, one64);
    let src_ent = idx_addr(b, pool_base, next_si, stride24);
    let dst_ent = idx_addr(b, pool_base, si, stride24);
    let sb = b.load(U64, src_ent);
    let sm = load_off(b, U64, src_ent, 8);
    let sl = load_off(b, U64, src_ent, 16);
    b.store(dst_ent, sb);
    store_off(b, dst_ent, 8, sm);
    store_off(b, dst_ent, 16, sl);
    b.jump(shift_loop, vec![next_si]);

    b.at(push_blk);
    let p_cnt = load_off(b, U64, ctx, OFF_VK_POOL_COUNT);
    let p_bytes = load_off(b, U64, ctx, OFF_VK_POOL_BYTES);
    let dst = idx_addr(b, pool_base, p_cnt, stride24);
    b.store(dst, vk_buf);
    store_off(b, dst, 8, vk_mem);
    store_off(b, dst, 16, alloc_len);
    let next_pcnt = b.binary(Binary::Add, p_cnt, one64);
    let next_pbytes = b.binary(Binary::Add, p_bytes, alloc_len);
    store_off(b, ctx, OFF_VK_POOL_COUNT, next_pcnt);
    store_off(b, ctx, OFF_VK_POOL_BYTES, next_pbytes);
    b.jump(next_blk, vec![]);
}

/// Enters explicit CPU execution mode (`with gpu.cpu()`).
pub(super) fn cpu_enter() -> Function {
    let mut b = Builder::new();
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let cur = b.load(U64, state);
    let one = b.int(Bits::B64, 1);
    let next = b.binary(Binary::Add, cur, one);
    b.store(state, next);
    b.ret(vec![]);
    b.finish(&[])
}

/// Exits explicit CPU execution mode (`with gpu.cpu()`).
pub(super) fn cpu_exit() -> Function {
    let mut b = Builder::new();
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let cur = b.load(U64, state);
    let zero = b.int(Bits::B64, 0);
    let pos = b.compare(Compare::LessU, zero, cur);
    let (dec_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);
    branch(&mut b, pos, dec_blk, vec![], done_blk, vec![]);

    b.at(dec_blk);
    let one = b.int(Bits::B64, 1);
    let next = b.binary(Binary::Sub, cur, one);
    b.store(state, next);
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);
    b.finish(&[])
}

/// Fails loudly with a clear error on stderr and exits with status 1 when an
/// unhandled `<Gpu>` program runs on a machine without a GPU device.
pub(super) fn fail_no_device() -> Function {
    let mut b = Builder::new();
    const MSG: &[u8] = b"smith: no GPU device available (Metal/Vulkan); run under `with gpu.cpu()` or check `gpu.available()` to execute on CPU\n";
    let buf = frame(&mut b, (MSG.len() as u64).next_multiple_of(8));
    store_bytes(&mut b, buf, MSG);
    let len = b.int(Bits::B64, MSG.len() as u64);
    b.emit(
        Op::System {
            call: System::Write(Stream::Stderr),
            args: vec![buf, len],
        },
        &[],
    );
    let one = b.int(Bits::B8, 1);
    b.exit(one);
    b.ret(vec![]);
    b.finish(&[])
}

/// Prints a concise Metal runtime error diagnostic (error code +
/// `NSError.localizedDescription` when `err_obj != 0`) to stderr and exits with
/// status 1 so Metal shader, pipeline, buffer, or dispatch failures are never
/// swallowed silently.
pub(super) fn fail_metal() -> Function {
    let mut b = Builder::new();
    let [ctx, code, err_obj] = b.params(&[ADDR, U64, U64])[..] else {
        unreachable!()
    };

    // Emit "smith: Metal error #<digit>" (21 bytes) into a single stack buffer
    // to keep the generated native executable compact across all targets.
    const PREFIX: &[u8] = b"smith: Metal error #";
    let msg_buf = frame(&mut b, 24);
    store_bytes(&mut b, msg_buf, PREFIX);
    let mask = b.int(Bits::B64, 0xf);
    let digit64 = b.binary(Binary::And, code, mask);
    let digit8 = b.narrow(digit64, Bits::B8);
    let ascii0 = b.int(Bits::B8, u64::from(b'0'));
    let ch = b.binary(Binary::Add, digit8, ascii0);
    let digit_slot = at_off(&mut b, msg_buf, PREFIX.len() as u64);
    b.store(digit_slot, ch);
    let msg_len = b.int(Bits::B64, (PREFIX.len() + 1) as u64);
    b.emit(
        Op::System {
            call: System::Write(Stream::Stderr),
            args: vec![msg_buf, msg_len],
        },
        &[],
    );

    let zero64 = b.int(Bits::B64, 0);
    let has_err = b.compare(Compare::LessU, zero64, err_obj);
    let (print_err, _) = b.block(&[]);
    let (finish_blk, _) = b.block(&[]);
    branch(&mut b, has_err, print_err, vec![], finish_blk, vec![]);

    b.at(print_err);
    let arg_buf = frame(&mut b, 64);
    let scratch = frame(&mut b, 8);
    let msg_send = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let sel_loc = load_off(&mut b, U64, ctx, OFF_SEL_LOC_DESC);
    let sel_utf8 = load_off(&mut b, U64, ctx, OFF_SEL_UTF8_STR);
    let desc = call_c(&mut b, arg_buf, msg_send, &[err_obj, sel_loc]);
    let has_desc = b.compare(Compare::LessU, zero64, desc);
    let (get_utf8, _) = b.block(&[]);
    branch(&mut b, has_desc, get_utf8, vec![], finish_blk, vec![]);

    b.at(get_utf8);
    let cstr_u64 = call_c(&mut b, arg_buf, msg_send, &[desc, sel_utf8]);
    let has_cstr = b.compare(Compare::LessU, zero64, cstr_u64);
    let (write_sep, _) = b.block(&[]);
    branch(&mut b, has_cstr, write_sep, vec![], finish_blk, vec![]);

    b.at(write_sep);
    let sep = frame(&mut b, 8);
    store_bytes(&mut b, sep, b": ");
    let two64 = b.int(Bits::B64, 2);
    b.emit(
        Op::System {
            call: System::Write(Stream::Stderr),
            args: vec![sep, two64],
        },
        &[],
    );
    let cstr = u64_to_addr(&mut b, scratch, cstr_u64);
    let max_len = b.int(Bits::B64, 4096);
    let one64 = b.int(Bits::B64, 1);
    let nul8 = b.int(Bits::B8, 0);
    let (len_loop, lp) = b.block(&[U64]);
    let [cur_len] = lp[..] else { unreachable!() };
    let (len_check, _) = b.block(&[]);
    let (len_step, _) = b.block(&[]);
    let (write_cstr, _) = b.block(&[]);
    b.jump(len_loop, vec![zero64]);

    b.at(len_loop);
    let under_max = b.compare(Compare::LessU, cur_len, max_len);
    branch(&mut b, under_max, len_check, vec![], write_cstr, vec![]);

    b.at(len_check);
    let ch_addr = b.binary(Binary::Add, cstr, cur_len);
    let ch = b.load(U8, ch_addr);
    let is_nul = b.compare(Compare::Equal, ch, nul8);
    branch(&mut b, is_nul, write_cstr, vec![], len_step, vec![]);

    b.at(len_step);
    let next_len = b.binary(Binary::Add, cur_len, one64);
    b.jump(len_loop, vec![next_len]);

    b.at(write_cstr);
    b.emit(
        Op::System {
            call: System::Write(Stream::Stderr),
            args: vec![cstr, cur_len],
        },
        &[],
    );
    b.jump(finish_blk, vec![]);

    b.at(finish_blk);
    let nl = frame(&mut b, 8);
    store_bytes(&mut b, nl, b"\n");
    let one_b = b.int(Bits::B64, 1);
    b.emit(
        Op::System {
            call: System::Write(Stream::Stderr),
            args: vec![nl, one_b],
        },
        &[],
    );
    let one = b.int(Bits::B8, 1);
    b.exit(one);
    b.ret(vec![]);
    b.finish(&[])
}

/// Returns `1` iff `SMITH_GPU_DISABLE=1` or `SMITH_GPU_DISABLE=true` is set.
pub(super) fn is_disabled() -> Function {
    let mut b = Builder::new();
    let (macos_blk, _) = b.block(&[]);
    let (check_win_blk, _) = b.block(&[]);
    let (win_blk, _) = b.block(&[]);
    let (linux_blk, _) = b.block(&[]);
    let (read_loop, read_params) = b.block(&[U64]);
    let [matched_in] = read_params[..] else {
        unreachable!()
    };
    let (read_err_blk, _) = b.block(&[]);
    let (scan_loop, scan_params) = b.block(&[U64, U64]);
    let [idx, cur_m] = scan_params[..] else {
        unreachable!()
    };
    let (scan_body, _) = b.block(&[]);
    let (skip_blk, _) = b.block(&[]);
    let (cmp_blk, _) = b.block(&[]);
    let (match_blk, _) = b.block(&[]);
    let (mismatch_blk, _) = b.block(&[]);
    let (check_val_blk, _) = b.block(&[]);
    let (close_yes_blk, _) = b.block(&[]);
    let (close_no_blk, _) = b.block(&[]);
    let (yes_blk, _) = b.block(&[]);
    let (no_blk, _) = b.block(&[]);

    let kind = raw(&mut b, Raw::Kind, vec![]);
    let one64 = b.int(Bits::B64, 1);
    let is_macos = b.compare(Compare::Equal, kind, one64);
    branch(&mut b, is_macos, macos_blk, vec![], check_win_blk, vec![]);

    // macOS: getenv("SMITH_GPU_DISABLE") -> check first char is '1' or 't'.
    b.at(macos_blk);
    let env_name = frame(&mut b, 24);
    let scratch = frame(&mut b, 8);
    store_bytes(&mut b, env_name, b"SMITH_GPU_DISABLE\0");
    let ptr = raw(&mut b, Raw::GpuGetenv, vec![env_name]);
    let zero_m = b.int(Bits::B64, 0);
    let is_null = b.compare(Compare::Equal, ptr, zero_m);
    let (mac_not_null, _) = b.block(&[]);
    branch(&mut b, is_null, no_blk, vec![], mac_not_null, vec![]);

    b.at(mac_not_null);
    let enosys = b.int(Bits::B64, (-38i64) as u64);
    let is_enosys = b.compare(Compare::Equal, ptr, enosys);
    let (mac_check_ch, _) = b.block(&[]);
    branch(&mut b, is_enosys, no_blk, vec![], mac_check_ch, vec![]);

    b.at(mac_check_ch);
    let p_addr = u64_to_addr(&mut b, scratch, ptr);
    let ch = b.load(U8, p_addr);
    let ch1 = b.int(Bits::B8, u64::from(b'1'));
    let is1 = b.compare(Compare::Equal, ch, ch1);
    let (mac_check_t, _) = b.block(&[]);
    branch(&mut b, is1, yes_blk, vec![], mac_check_t, vec![]);

    b.at(mac_check_t);
    let cht = b.int(Bits::B8, u64::from(b't'));
    let ist = b.compare(Compare::Equal, ch, cht);
    branch(&mut b, ist, yes_blk, vec![], no_blk, vec![]);

    // Windows: Raw::GpuGetenv returns 1 if set to "1"/"true", 0 otherwise.
    b.at(check_win_blk);
    let two64 = b.int(Bits::B64, 2);
    let is_win = b.compare(Compare::Equal, kind, two64);
    branch(&mut b, is_win, win_blk, vec![], linux_blk, vec![]);

    b.at(win_blk);
    let env_name_w = frame(&mut b, 24);
    store_bytes(&mut b, env_name_w, b"SMITH_GPU_DISABLE\0");
    let wres = raw(&mut b, Raw::GpuGetenv, vec![env_name_w]);
    let one_w = b.int(Bits::B64, 1);
    let is_w_yes = b.compare(Compare::Equal, wres, one_w);
    branch(&mut b, is_w_yes, yes_blk, vec![], no_blk, vec![]);

    // Linux: scan /proc/self/environ for "SMITH_GPU_DISABLE=" followed by '1' or 't'.
    b.at(linux_blk);
    let path = frame(&mut b, 24);
    store_bytes(&mut b, path, b"/proc/self/environ\0");
    let at_fdcwd = b.int(Bits::B64, (-100i64) as u64);
    let zero64 = b.int(Bits::B64, 0);
    let fd = raw(&mut b, Raw::GpuOpen, vec![at_fdcwd, path, zero64, zero64]);
    let open_fail = b.compare(Compare::LessS, fd, zero64);
    let (open_ok_blk, _) = b.block(&[]);
    branch(&mut b, open_fail, no_blk, vec![], open_ok_blk, vec![]);

    b.at(open_ok_blk);
    let buf = frame(&mut b, 256);
    let needle = frame(&mut b, 24);
    const NEEDLE: &[u8] = b"SMITH_GPU_DISABLE=";
    store_bytes(&mut b, needle, NEEDLE);
    let start_m = b.int(Bits::B64, 0);
    b.jump(read_loop, vec![start_m]);

    b.at(read_loop);
    let chunk_len = b.int(Bits::B64, 256);
    let n = raw(&mut b, Raw::GpuRead, vec![fd, buf, chunk_len]);
    let zero_r = b.int(Bits::B64, 0);
    let has_bytes = b.compare(Compare::LessS, zero_r, n);
    let zero_idx = b.int(Bits::B64, 0);
    branch(
        &mut b,
        has_bytes,
        scan_loop,
        vec![zero_idx, matched_in],
        read_err_blk,
        vec![],
    );

    b.at(read_err_blk);
    let eintr = b.int(Bits::B64, (-4i64) as u64);
    let is_eintr = b.compare(Compare::Equal, n, eintr);
    branch(
        &mut b,
        is_eintr,
        read_loop,
        vec![matched_in],
        close_no_blk,
        vec![],
    );

    b.at(scan_loop);
    let at_end = b.compare(Compare::Equal, idx, n);
    branch(&mut b, at_end, read_loop, vec![cur_m], scan_body, vec![]);

    b.at(scan_body);
    let c_addr = b.binary(Binary::Add, buf, idx);
    let c = b.load(U8, c_addr);
    let skip_sentinel = b.int(Bits::B64, u64::MAX);
    let is_skipping = b.compare(Compare::Equal, cur_m, skip_sentinel);
    let (not_skip, _) = b.block(&[]);
    branch(&mut b, is_skipping, skip_blk, vec![], not_skip, vec![]);

    b.at(not_skip);
    let needle_len = b.int(Bits::B64, NEEDLE.len() as u64);
    let is_val = b.compare(Compare::Equal, cur_m, needle_len);
    branch(&mut b, is_val, check_val_blk, vec![], cmp_blk, vec![]);

    b.at(check_val_blk);
    let b1 = b.int(Bits::B8, u64::from(b'1'));
    let is_b1 = b.compare(Compare::Equal, c, b1);
    let (check_bt, _) = b.block(&[]);
    branch(&mut b, is_b1, close_yes_blk, vec![], check_bt, vec![]);

    b.at(check_bt);
    let bt = b.int(Bits::B8, u64::from(b't'));
    let is_bt = b.compare(Compare::Equal, c, bt);
    branch(&mut b, is_bt, close_yes_blk, vec![], mismatch_blk, vec![]);

    b.at(skip_blk);
    let nul8 = b.int(Bits::B8, 0);
    let is_nul = b.compare(Compare::Equal, c, nul8);
    let reset_m = b.int(Bits::B64, 0);
    let next_m_skip = b.choose(is_nul, reset_m, skip_sentinel);
    let step1 = b.int(Bits::B64, 1);
    let next_idx1 = b.binary(Binary::Add, idx, step1);
    b.jump(scan_loop, vec![next_idx1, next_m_skip]);

    b.at(cmp_blk);
    let exp_addr = b.binary(Binary::Add, needle, cur_m);
    let exp = b.load(U8, exp_addr);
    let eq = b.compare(Compare::Equal, c, exp);
    branch(&mut b, eq, match_blk, vec![], mismatch_blk, vec![]);

    b.at(match_blk);
    let step2 = b.int(Bits::B64, 1);
    let next_m = b.binary(Binary::Add, cur_m, step2);
    let next_idx2 = b.binary(Binary::Add, idx, step2);
    b.jump(scan_loop, vec![next_idx2, next_m]);

    b.at(mismatch_blk);
    let nul8_2 = b.int(Bits::B8, 0);
    let is_nul2 = b.compare(Compare::Equal, c, nul8_2);
    let reset_m2 = b.int(Bits::B64, 0);
    let next_m_mis = b.choose(is_nul2, reset_m2, skip_sentinel);
    let step3 = b.int(Bits::B64, 1);
    let next_idx3 = b.binary(Binary::Add, idx, step3);
    b.jump(scan_loop, vec![next_idx3, next_m_mis]);

    b.at(close_yes_blk);
    let _ = raw(&mut b, Raw::GpuClose, vec![fd]);
    b.jump(yes_blk, vec![]);

    b.at(close_no_blk);
    let _ = raw(&mut b, Raw::GpuClose, vec![fd]);
    b.jump(no_blk, vec![]);

    b.at(yes_blk);
    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8]);

    b.at(no_blk);
    let zero8 = b.int(Bits::B8, 0);
    b.ret(vec![zero8]);

    b.finish(&[U8])
}

/// Initializes Metal in `ctx`. Returns `1` on success, `0` on failure.
pub(super) fn init_metal() -> Function {
    let mut b = Builder::new();
    let [ctx] = b.params(&[ADDR])[..] else {
        unreachable!()
    };
    let (fail_blk, _) = b.block(&[]);
    let str_buf = frame(&mut b, 64);
    let arg_buf = frame(&mut b, 64);
    let zero64 = b.int(Bits::B64, 0);

    // dlopen Metal.framework
    store_bytes(
        &mut b,
        str_buf,
        b"/System/Library/Frameworks/Metal.framework/Metal\0",
    );
    let mtl_lib = raw(&mut b, Raw::GpuDlOpen, vec![str_buf]);
    let ok1 = b.compare(Compare::Equal, mtl_lib, zero64);
    let (s2, _) = b.block(&[]);
    branch(&mut b, ok1, fail_blk, vec![], s2, vec![]);

    b.at(s2);
    store_bytes(&mut b, str_buf, b"/usr/lib/libobjc.A.dylib\0");
    let objc_lib = raw(&mut b, Raw::GpuDlOpen, vec![str_buf]);
    let ok2 = b.compare(Compare::Equal, objc_lib, zero64);
    let (s3, _) = b.block(&[]);
    branch(&mut b, ok2, fail_blk, vec![], s3, vec![]);

    b.at(s3);
    let create_dev = dlsym_str(&mut b, mtl_lib, str_buf, b"MTLCreateSystemDefaultDevice\0");
    let objc_get_class = dlsym_str(&mut b, objc_lib, str_buf, b"objc_getClass\0");
    let sel_reg = dlsym_str(&mut b, objc_lib, str_buf, b"sel_registerName\0");
    let msg_send = dlsym_str(&mut b, objc_lib, str_buf, b"objc_msgSend\0");
    let ar_push = dlsym_str(&mut b, objc_lib, str_buf, b"objc_autoreleasePoolPush\0");
    let ar_pop = dlsym_str(&mut b, objc_lib, str_buf, b"objc_autoreleasePoolPop\0");

    let miss_cd = b.compare(Compare::Equal, create_dev, zero64);
    let (s4, _) = b.block(&[]);
    branch(&mut b, miss_cd, fail_blk, vec![], s4, vec![]);

    b.at(s4);
    let miss_ms = b.compare(Compare::Equal, msg_send, zero64);
    let (s5, _) = b.block(&[]);
    branch(&mut b, miss_ms, fail_blk, vec![], s5, vec![]);

    b.at(s5);
    let device = call_c(&mut b, arg_buf, create_dev, &[]);
    let no_dev = b.compare(Compare::Equal, device, zero64);
    let (s6, _) = b.block(&[]);
    branch(&mut b, no_dev, fail_blk, vec![], s6, vec![]);

    b.at(s6);
    let sel_new_queue = reg_sel(&mut b, arg_buf, sel_reg, str_buf, b"newCommandQueue\0");
    let queue = call_c(&mut b, arg_buf, msg_send, &[device, sel_new_queue]);
    let no_q = b.compare(Compare::Equal, queue, zero64);
    let (s7, _) = b.block(&[]);
    branch(&mut b, no_q, fail_blk, vec![], s7, vec![]);

    b.at(s7);
    let a = at_off(&mut b, ctx, OFF_MTL_DEVICE);
    b.store(a, device);
    let a = at_off(&mut b, ctx, OFF_MTL_QUEUE);
    b.store(a, queue);
    let a = at_off(&mut b, ctx, OFF_OBJC_GET_CLASS);
    b.store(a, objc_get_class);
    let a = at_off(&mut b, ctx, OFF_SEL_REGISTER);
    b.store(a, sel_reg);
    let a = at_off(&mut b, ctx, OFF_OBJC_MSG_SEND);
    b.store(a, msg_send);
    let a = at_off(&mut b, ctx, OFF_AUTORELEASE_PUSH);
    b.store(a, ar_push);
    let a = at_off(&mut b, ctx, OFF_AUTORELEASE_POP);
    b.store(a, ar_pop);

    let sels: &[(u64, &[u8])] = &[
        (OFF_SEL_NEW_BUF_LEN, b"newBufferWithLength:options:\0"),
        (OFF_SEL_CONTENTS, b"contents\0"),
        (OFF_SEL_RELEASE, b"release\0"),
        (OFF_SEL_ALLOC, b"alloc\0"),
        (OFF_SEL_INIT_BYTES, b"initWithBytes:length:encoding:\0"),
        (OFF_SEL_NEW_LIB, b"newLibraryWithSource:options:error:\0"),
        (OFF_SEL_NEW_FN, b"newFunctionWithName:\0"),
        (
            OFF_SEL_NEW_PSO,
            b"newComputePipelineStateWithFunction:error:\0",
        ),
        (OFF_SEL_CMD_BUF, b"commandBufferWithUnretainedReferences\0"),
        (OFF_SEL_COMP_ENC, b"computeCommandEncoder\0"),
        (OFF_SEL_SET_PSO, b"setComputePipelineState:\0"),
        (OFF_SEL_SET_BUF, b"setBuffer:offset:atIndex:\0"),
        (OFF_SEL_SET_BYTES, b"setBytes:length:atIndex:\0"),
        (
            OFF_SEL_DISPATCH,
            b"dispatchThreadgroups:threadsPerThreadgroup:\0",
        ),
        (OFF_SEL_END_ENC, b"endEncoding\0"),
        (OFF_SEL_COMMIT, b"commit\0"),
        (OFF_SEL_WAIT, b"waitUntilCompleted\0"),
        (OFF_SEL_WAIT_SCHED, b"waitUntilScheduled\0"),
        (OFF_SEL_LOC_DESC, b"localizedDescription\0"),
        (OFF_SEL_UTF8_STR, b"UTF8String\0"),
        (OFF_SEL_STATUS, b"status\0"),
        (OFF_SEL_ERROR, b"error\0"),
        (OFF_SEL_LENGTH, b"length\0"),
        (OFF_SEL_RETAIN, b"retain\0"),
    ];
    for &(off, name) in sels {
        let sel = reg_sel(&mut b, arg_buf, sel_reg, str_buf, name);
        let addr = at_off(&mut b, ctx, off);
        b.store(addr, sel);
    }
    store_bytes(&mut b, str_buf, b"NSString\0");
    let ns_cls = call_c(&mut b, arg_buf, objc_get_class, &[str_buf]);
    let addr = at_off(&mut b, ctx, OFF_CLS_NSSTRING);
    b.store(addr, ns_cls);

    store_off(&mut b, ctx, OFF_MTL_BATCH_CMD, zero64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_ENC, zero64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_COUNT, zero64);
    store_off(&mut b, ctx, OFF_MTL_INFLIGHT_CMD, zero64);
    store_off(&mut b, ctx, OFF_MTL_POOL_COUNT, zero64);
    store_off(&mut b, ctx, OFF_MTL_POOL_BYTES, zero64);
    store_off(&mut b, ctx, OFF_MTL_PEND_COUNT, zero64);
    store_off(&mut b, ctx, OFF_MTL_SHARED_LIB, zero64);
    store_off(&mut b, ctx, OFF_MTL_BLIT_INIT, zero64);
    store_off(&mut b, ctx, OFF_MTL_BLIT_PSO, zero64);
    store_off(&mut b, ctx, OFF_MTL_TEX_CACHE_NEXT, zero64);

    // `MTLGPUFamilyApple7` (1007) = Apple Silicon M1+ with native hardware
    // `simdgroup_matrix` (`simdgroup_float8x8`) support.
    let sel_supports_family = reg_sel(&mut b, arg_buf, sel_reg, str_buf, b"supportsFamily:\0");
    let apple7 = b.int(Bits::B64, 1007);
    let simd_raw = call_c(
        &mut b,
        arg_buf,
        msg_send,
        &[device, sel_supports_family, apple7],
    );
    let mask_u8 = b.int(Bits::B64, 0xff);
    let simd_byte = b.binary(Binary::And, simd_raw, mask_u8);
    let has_simd = b.compare(Compare::LessU, zero64, simd_byte);
    let one64 = b.int(Bits::B64, 1);
    let simd_flag = b.choose(has_simd, one64, zero64);
    let addr = at_off(&mut b, ctx, OFF_MTL_SIMDGROUP);
    b.store(addr, simd_flag);

    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8]);

    b.at(fail_blk);
    let zero8 = b.int(Bits::B8, 0);
    b.ret(vec![zero8]);

    b.finish(&[U8])
}

/// Flushes any in-flight async Metal command buffer and any pending batched
/// Metal compute command buffer in `ctx`: waits for completion, checks `status`,
/// releases retained encoders and command buffers, and drains pending-free
/// buffers into the ready recycling pool.
pub(super) fn flush_metal(fail_metal_fn: usize) -> Function {
    let mut b = Builder::new();
    let [ctx] = b.params(&[ADDR])[..] else {
        unreachable!()
    };
    let zero64 = b.int(Bits::B64, 0);
    let inflight = load_off(&mut b, U64, ctx, OFF_MTL_INFLIGHT_CMD);
    let cmd = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_CMD);
    let any_cmd = b.binary(Binary::Or, inflight, cmd);
    let is_empty = b.compare(Compare::Equal, any_cmd, zero64);
    let (done_blk, _) = b.block(&[]);
    let (flush_blk, _) = b.block(&[]);
    branch(&mut b, is_empty, done_blk, vec![], flush_blk, vec![]);

    b.at(flush_blk);
    let arg_buf = frame(&mut b, 64);
    let ar_push = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_PUSH);
    let ar_pop = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_POP);
    let flush_pool = call_c(&mut b, arg_buf, ar_push, &[]);
    let msg_send = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let sel_end = load_off(&mut b, U64, ctx, OFF_SEL_END_ENC);
    let sel_rel = load_off(&mut b, U64, ctx, OFF_SEL_RELEASE);
    let sel_com = load_off(&mut b, U64, ctx, OFF_SEL_COMMIT);
    let sel_wait = load_off(&mut b, U64, ctx, OFF_SEL_WAIT);
    let sel_status = load_off(&mut b, U64, ctx, OFF_SEL_STATUS);
    let sel_error = load_off(&mut b, U64, ctx, OFF_SEL_ERROR);
    let err_status = b.int(Bits::B64, MTL_CMD_BUF_STATUS_ERROR);

    // 1. Wait for any previously async-committed command buffer to complete.
    let has_inflight = b.compare(Compare::LessU, zero64, inflight);
    let (wait_inflight_blk, _) = b.block(&[]);
    let (check_batch_blk, _) = b.block(&[]);
    branch(
        &mut b,
        has_inflight,
        wait_inflight_blk,
        vec![],
        check_batch_blk,
        vec![],
    );

    b.at(wait_inflight_blk);
    store_off(&mut b, ctx, OFF_MTL_INFLIGHT_CMD, zero64);
    let _ = call_c(&mut b, arg_buf, msg_send, &[inflight, sel_wait]);
    let inf_status = call_c(&mut b, arg_buf, msg_send, &[inflight, sel_status]);
    let is_inf_err = b.compare(Compare::Equal, inf_status, err_status);
    let (inf_err_blk, _) = b.block(&[]);
    let (rel_inf_blk, _) = b.block(&[]);
    branch(&mut b, is_inf_err, inf_err_blk, vec![], rel_inf_blk, vec![]);

    b.at(inf_err_blk);
    let inf_err_obj = call_c(&mut b, arg_buf, msg_send, &[inflight, sel_error]);
    let err_exec_inf = b.int(Bits::B64, MTL_ERR_CMD_EXEC);
    let _ = b.call(fail_metal_fn, vec![ctx, err_exec_inf, inf_err_obj], &[]);
    b.jump(rel_inf_blk, vec![]);

    b.at(rel_inf_blk);
    let _ = call_c(&mut b, arg_buf, msg_send, &[inflight, sel_rel]);
    b.jump(check_batch_blk, vec![]);

    // 2. End, commit, and wait on any open batched compute command buffer.
    b.at(check_batch_blk);
    let has_batch = b.compare(Compare::LessU, zero64, cmd);
    let (flush_batch_blk, _) = b.block(&[]);
    let (drain_start_blk, _) = b.block(&[]);
    branch(
        &mut b,
        has_batch,
        flush_batch_blk,
        vec![],
        drain_start_blk,
        vec![],
    );

    b.at(flush_batch_blk);
    let enc = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_ENC);
    store_off(&mut b, ctx, OFF_MTL_BATCH_CMD, zero64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_ENC, zero64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_COUNT, zero64);

    let _ = call_c(&mut b, arg_buf, msg_send, &[enc, sel_end]);
    let _ = call_c(&mut b, arg_buf, msg_send, &[enc, sel_rel]);
    let _ = call_c(&mut b, arg_buf, msg_send, &[cmd, sel_com]);
    let _ = call_c(&mut b, arg_buf, msg_send, &[cmd, sel_wait]);

    let cmd_status = call_c(&mut b, arg_buf, msg_send, &[cmd, sel_status]);
    let is_cmd_err = b.compare(Compare::Equal, cmd_status, err_status);
    let (err_blk, _) = b.block(&[]);
    let (rel_cmd_blk, _) = b.block(&[]);
    branch(&mut b, is_cmd_err, err_blk, vec![], rel_cmd_blk, vec![]);

    b.at(err_blk);
    let cmd_err_obj = call_c(&mut b, arg_buf, msg_send, &[cmd, sel_error]);
    let err_exec = b.int(Bits::B64, MTL_ERR_CMD_EXEC);
    let _ = b.call(fail_metal_fn, vec![ctx, err_exec, cmd_err_obj], &[]);
    b.jump(rel_cmd_blk, vec![]);

    b.at(rel_cmd_blk);
    let _ = call_c(&mut b, arg_buf, msg_send, &[cmd, sel_rel]);
    b.jump(drain_start_blk, vec![]);

    // 3. Move buffers freed while command buffers were open/in-flight into the ready pool.
    b.at(drain_start_blk);
    let pend_cnt = load_off(&mut b, U64, ctx, OFF_MTL_PEND_COUNT);
    store_off(&mut b, ctx, OFF_MTL_PEND_COUNT, zero64);
    let pend_base = at_off(&mut b, ctx, OFF_MTL_PEND);
    let stride16 = b.int(Bits::B64, MTL_POOL_STRIDE);
    let one64 = b.int(Bits::B64, 1);

    let (drain_loop, dp) = b.block(&[U64]);
    let [di] = dp[..] else { unreachable!() };
    let (drain_body, _) = b.block(&[]);
    let (drain_next, _) = b.block(&[]);
    let (pop_pool_blk, _) = b.block(&[]);
    b.jump(drain_loop, vec![zero64]);

    b.at(drain_loop);
    let d_more = b.compare(Compare::LessU, di, pend_cnt);
    branch(&mut b, d_more, drain_body, vec![], pop_pool_blk, vec![]);

    b.at(drain_body);
    let p_ent = idx_addr(&mut b, pend_base, di, stride16);
    let ph = b.load(U64, p_ent);
    let plen = load_off(&mut b, U64, p_ent, 8);
    emit_mtl_pool_push(&mut b, ctx, arg_buf, msg_send, ph, plen, drain_next);

    b.at(drain_next);
    let next_di = b.binary(Binary::Add, di, one64);
    b.jump(drain_loop, vec![next_di]);

    b.at(pop_pool_blk);
    let _ = call_c(&mut b, arg_buf, ar_pop, &[flush_pool]);
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);
    b.finish(&[])
}

/// Initializes Vulkan 1.1 compute in `ctx`. Returns `1` on success, `0` on failure.
pub(super) fn init_vulkan() -> Function {
    let mut b = Builder::new();
    let [ctx, kind] = b.params(&[ADDR, U64])[..] else {
        unreachable!()
    };
    let (fail_blk, _) = b.block(&[]);
    let str_buf = frame(&mut b, 48);
    let arg_buf = frame(&mut b, 64);
    let zero64 = b.int(Bits::B64, 0);
    let zero32 = b.int(Bits::B32, 0);

    // Choose "vulkan-1.dll" on Windows (kind == 2), "libvulkan.so.1" on Linux.
    let two64 = b.int(Bits::B64, 2);
    let is_win = b.compare(Compare::Equal, kind, two64);
    let (win_path, _) = b.block(&[]);
    let (lin_path, _) = b.block(&[]);
    let (do_open, _) = b.block(&[]);
    branch(&mut b, is_win, win_path, vec![], lin_path, vec![]);

    b.at(win_path);
    store_bytes(&mut b, str_buf, b"vulkan-1.dll\0");
    b.jump(do_open, vec![]);

    b.at(lin_path);
    store_bytes(&mut b, str_buf, b"libvulkan.so.1\0");
    b.jump(do_open, vec![]);

    b.at(do_open);
    let vk_lib = raw(&mut b, Raw::GpuDlOpen, vec![str_buf]);
    let no_lib = b.compare(Compare::Equal, vk_lib, zero64);
    let (s_sym, _) = b.block(&[]);
    branch(&mut b, no_lib, fail_blk, vec![], s_sym, vec![]);

    b.at(s_sym);
    let get_inst_proc = dlsym_str(&mut b, vk_lib, str_buf, b"vkGetInstanceProcAddr\0");
    let no_gipa = b.compare(Compare::Equal, get_inst_proc, zero64);
    let (s_ci, _) = b.block(&[]);
    branch(&mut b, no_gipa, fail_blk, vec![], s_ci, vec![]);

    b.at(s_ci);
    let vk_create_inst = vk_proc(
        &mut b,
        arg_buf,
        get_inst_proc,
        zero64,
        str_buf,
        b"vkCreateInstance\0",
    );
    let no_ci = b.compare(Compare::Equal, vk_create_inst, zero64);
    let (s_inst, _) = b.block(&[]);
    branch(&mut b, no_ci, fail_blk, vec![], s_inst, vec![]);

    // VkApplicationInfo (48 bytes) + VkInstanceCreateInfo (64 bytes)
    b.at(s_inst);
    let app_info = frame(&mut b, 48);
    zero_mem(&mut b, app_info, 48);
    let api_ver = b.int(Bits::B32, (1 << 22) | (1 << 12)); // VK_API_VERSION_1_1
    let a = at_off(&mut b, app_info, 44);
    b.store(a, api_ver);

    let inst_info = frame(&mut b, 64);
    zero_mem(&mut b, inst_info, 64);
    let stype_inst = b.int(Bits::B32, 1);
    b.store(inst_info, stype_inst);
    let a = at_off(&mut b, inst_info, 24);
    b.store(a, app_info);

    let inst_out = frame(&mut b, 8);
    b.store(inst_out, zero64);
    let rc = call_c(
        &mut b,
        arg_buf,
        vk_create_inst,
        &[inst_info, zero64, inst_out],
    );
    let rc32 = b.narrow(rc, Bits::B32);
    let inst_ok = b.compare(Compare::Equal, rc32, zero32);
    let (s_enum, _) = b.block(&[]);
    branch(&mut b, inst_ok, s_enum, vec![], fail_blk, vec![]);

    b.at(s_enum);
    let instance = b.load(U64, inst_out);
    let a = at_off(&mut b, ctx, OFF_VK_INSTANCE);
    b.store(a, instance);

    let vk_enum_pd = vk_proc(
        &mut b,
        arg_buf,
        get_inst_proc,
        instance,
        str_buf,
        b"vkEnumeratePhysicalDevices\0",
    );
    let vk_get_qfp = vk_proc(
        &mut b,
        arg_buf,
        get_inst_proc,
        instance,
        str_buf,
        b"vkGetPhysicalDeviceQueueFamilyProperties\0",
    );
    let vk_get_mp = vk_proc(
        &mut b,
        arg_buf,
        get_inst_proc,
        instance,
        str_buf,
        b"vkGetPhysicalDeviceMemoryProperties\0",
    );
    let vk_create_dev = vk_proc(
        &mut b,
        arg_buf,
        get_inst_proc,
        instance,
        str_buf,
        b"vkCreateDevice\0",
    );
    let vk_get_dev_proc = vk_proc(
        &mut b,
        arg_buf,
        get_inst_proc,
        instance,
        str_buf,
        b"vkGetDeviceProcAddr\0",
    );

    // Enumerate up to 8 physical devices.
    let pd_count_ptr = frame(&mut b, 8);
    let pd_cap = b.int(Bits::B32, 8);
    b.store(pd_count_ptr, pd_cap);
    let pds = frame(&mut b, 64);
    let _ = call_c(&mut b, arg_buf, vk_enum_pd, &[instance, pd_count_ptr, pds]);
    let pd_count = b.load(U32, pd_count_ptr);
    let has_pd = b.compare(Compare::LessU, zero32, pd_count);
    let (s_pd, _) = b.block(&[]);
    branch(&mut b, has_pd, s_pd, vec![], fail_blk, vec![]);

    b.at(s_pd);
    let phys_dev = b.load(U64, pds);
    let a = at_off(&mut b, ctx, OFF_VK_PHYS_DEV);
    b.store(a, phys_dev);

    // Find a compute queue family (up to 16 families * 24 bytes = 384 bytes).
    let qf_count_ptr = frame(&mut b, 8);
    let qf_cap = b.int(Bits::B32, 16);
    b.store(qf_count_ptr, qf_cap);
    let qf_buf = frame(&mut b, 384);
    let _ = call_c(
        &mut b,
        arg_buf,
        vk_get_qfp,
        &[phys_dev, qf_count_ptr, qf_buf],
    );
    let qf_count32 = b.load(U32, qf_count_ptr);
    let qf_count = b.widen(false, qf_count32, Bits::B64);

    let (qf_loop, qf_p) = b.block(&[U64]);
    let [qi] = qf_p[..] else { unreachable!() };
    let (qf_body, _) = b.block(&[]);
    let (qf_found, qf_fp) = b.block(&[U64]);
    let [q_fam] = qf_fp[..] else { unreachable!() };
    b.jump(qf_loop, vec![zero64]);

    b.at(qf_loop);
    let q_more = b.compare(Compare::LessU, qi, qf_count);
    branch(&mut b, q_more, qf_body, vec![], fail_blk, vec![]);

    b.at(qf_body);
    let c24 = b.int(Bits::B64, 24);
    let q_off = b.binary(Binary::Mul, qi, c24);
    let q_addr = b.binary(Binary::Add, qf_buf, q_off);
    let q_flags = b.load(U32, q_addr);
    let c_bit = b.int(Bits::B32, 2); // VK_QUEUE_COMPUTE_BIT
    let has_c = b.binary(Binary::And, q_flags, c_bit);
    let is_c = b.compare(Compare::LessU, zero32, has_c);
    let one64 = b.int(Bits::B64, 1);
    let next_qi = b.binary(Binary::Add, qi, one64);
    branch(&mut b, is_c, qf_found, vec![qi], qf_loop, vec![next_qi]);

    // Store queue family & copy memory type property flags into GpuCtx.
    b.at(qf_found);
    let a = at_off(&mut b, ctx, OFF_VK_QUEUE_FAMILY);
    b.store(a, q_fam);

    let mem_props = frame(&mut b, 528);
    let _ = call_c(&mut b, arg_buf, vk_get_mp, &[phys_dev, mem_props]);
    let mt_count32 = b.load(U32, mem_props);
    let mt_count = b.widen(false, mt_count32, Bits::B64);
    let a = at_off(&mut b, ctx, OFF_VK_MEM_TYPE_COUNT);
    b.store(a, mt_count);

    let (mt_loop, mt_p) = b.block(&[U64]);
    let [mi] = mt_p[..] else { unreachable!() };
    let (mt_body, _) = b.block(&[]);
    let (mt_done, _) = b.block(&[]);
    b.jump(mt_loop, vec![zero64]);

    b.at(mt_loop);
    let m_more = b.compare(Compare::LessU, mi, mt_count);
    branch(&mut b, m_more, mt_body, vec![], mt_done, vec![]);

    b.at(mt_body);
    let c8 = b.int(Bits::B64, 8);
    let c4 = b.int(Bits::B64, 4);
    let src_off = b.binary(Binary::Mul, mi, c8);
    let src_off4 = b.binary(Binary::Add, src_off, c4);
    let src_a = b.binary(Binary::Add, mem_props, src_off4);
    let m_flags = b.load(U32, src_a);
    let dst_off = b.binary(Binary::Mul, mi, c4);
    let dst_base = at_off(&mut b, ctx, OFF_VK_MEM_TYPE_FLAGS);
    let dst_a = b.binary(Binary::Add, dst_base, dst_off);
    b.store(dst_a, m_flags);
    let next_mi = b.binary(Binary::Add, mi, one64);
    b.jump(mt_loop, vec![next_mi]);

    // Create VkDevice: first try with f16/16-bit storage extensions, fallback to basic.
    b.at(mt_done);
    let prio = frame(&mut b, 8);
    let prio_bits = b.int(Bits::B32, 0x3f80_0000); // 1.0f32
    b.store(prio, prio_bits);

    let q_info = frame(&mut b, 40);
    zero_mem(&mut b, q_info, 40);
    let stype_dq = b.int(Bits::B32, 2);
    b.store(q_info, stype_dq);
    let q_fam32 = b.narrow(q_fam, Bits::B32);
    let a = at_off(&mut b, q_info, 20);
    b.store(a, q_fam32);
    let one32 = b.int(Bits::B32, 1);
    let a = at_off(&mut b, q_info, 24);
    b.store(a, one32);
    let a = at_off(&mut b, q_info, 32);
    b.store(a, prio);

    // Optional f16 feature structs + extension names.
    let f16_feat = frame(&mut b, 24);
    zero_mem(&mut b, f16_feat, 24);
    let stype_f16 = b.int(Bits::B32, 1_000_082_000);
    b.store(f16_feat, stype_f16);
    let a = at_off(&mut b, f16_feat, 16);
    b.store(a, one32);

    let s16_feat = frame(&mut b, 32);
    zero_mem(&mut b, s16_feat, 32);
    let stype_s16 = b.int(Bits::B32, 1_000_083_000);
    b.store(s16_feat, stype_s16);
    let a = at_off(&mut b, s16_feat, 8);
    b.store(a, f16_feat);
    let a = at_off(&mut b, s16_feat, 16);
    b.store(a, one32);

    let ext0 = frame(&mut b, 24);
    store_bytes(&mut b, ext0, b"VK_KHR_16bit_storage\0");
    let ext1 = frame(&mut b, 32);
    store_bytes(&mut b, ext1, b"VK_KHR_shader_float16_int8\0");
    let ext_ptrs = frame(&mut b, 16);
    b.store(ext_ptrs, ext0);
    let a = at_off(&mut b, ext_ptrs, 8);
    b.store(a, ext1);

    let vk_feats = frame(&mut b, 224);
    zero_mem(&mut b, vk_feats, 224);
    // VkPhysicalDeviceFeatures.shaderInt64 is field 40 (offset 160).
    let a = at_off(&mut b, vk_feats, 160);
    b.store(a, one32);

    let dev_info = frame(&mut b, 72);
    zero_mem(&mut b, dev_info, 72);
    let stype_dev = b.int(Bits::B32, 3);
    b.store(dev_info, stype_dev);
    let a = at_off(&mut b, dev_info, 8);
    b.store(a, s16_feat);
    let a = at_off(&mut b, dev_info, 20);
    b.store(a, one32);
    let a = at_off(&mut b, dev_info, 24);
    b.store(a, q_info);
    let two32 = b.int(Bits::B32, 2);
    let a = at_off(&mut b, dev_info, 48);
    b.store(a, two32);
    let a = at_off(&mut b, dev_info, 56);
    b.store(a, ext_ptrs);
    let a = at_off(&mut b, dev_info, 64);
    b.store(a, vk_feats);

    let dev_out = frame(&mut b, 8);
    b.store(dev_out, zero64);
    let rc_dev1 = call_c(
        &mut b,
        arg_buf,
        vk_create_dev,
        &[phys_dev, dev_info, zero64, dev_out],
    );
    let rc_dev1_32 = b.narrow(rc_dev1, Bits::B32);
    let dev1_ok = b.compare(Compare::Equal, rc_dev1_32, zero32);
    let (dev_fallback_i64, _) = b.block(&[]);
    let (dev_fallback_bare, _) = b.block(&[]);
    let (dev_ready, _) = b.block(&[]);
    branch(&mut b, dev1_ok, dev_ready, vec![], dev_fallback_i64, vec![]);

    b.at(dev_fallback_i64);
    let a = at_off(&mut b, dev_info, 8);
    b.store(a, zero64);
    let a = at_off(&mut b, dev_info, 48);
    b.store(a, zero32);
    let a = at_off(&mut b, dev_info, 56);
    b.store(a, zero64);
    let rc_dev2 = call_c(
        &mut b,
        arg_buf,
        vk_create_dev,
        &[phys_dev, dev_info, zero64, dev_out],
    );
    let rc_dev2_32 = b.narrow(rc_dev2, Bits::B32);
    let dev2_ok = b.compare(Compare::Equal, rc_dev2_32, zero32);
    branch(
        &mut b,
        dev2_ok,
        dev_ready,
        vec![],
        dev_fallback_bare,
        vec![],
    );

    b.at(dev_fallback_bare);
    let a = at_off(&mut b, dev_info, 64);
    b.store(a, zero64);
    let rc_dev3 = call_c(
        &mut b,
        arg_buf,
        vk_create_dev,
        &[phys_dev, dev_info, zero64, dev_out],
    );
    let rc_dev3_32 = b.narrow(rc_dev3, Bits::B32);
    let dev3_ok = b.compare(Compare::Equal, rc_dev3_32, zero32);
    branch(&mut b, dev3_ok, dev_ready, vec![], fail_blk, vec![]);

    b.at(dev_ready);
    let device = b.load(U64, dev_out);
    let a = at_off(&mut b, ctx, OFF_VK_DEVICE);
    b.store(a, device);

    // Get queue & create command pool.
    let vk_get_queue = vk_proc(
        &mut b,
        arg_buf,
        vk_get_dev_proc,
        device,
        str_buf,
        b"vkGetDeviceQueue\0",
    );
    let queue_out = frame(&mut b, 8);
    let _ = call_c(
        &mut b,
        arg_buf,
        vk_get_queue,
        &[device, q_fam, zero64, queue_out],
    );
    let queue = b.load(U64, queue_out);
    let a = at_off(&mut b, ctx, OFF_VK_QUEUE);
    b.store(a, queue);

    let vk_create_cp = vk_proc(
        &mut b,
        arg_buf,
        vk_get_dev_proc,
        device,
        str_buf,
        b"vkCreateCommandPool\0",
    );
    let cp_info = frame(&mut b, 24);
    zero_mem(&mut b, cp_info, 24);
    let stype_cp = b.int(Bits::B32, 39);
    b.store(cp_info, stype_cp);
    let a = at_off(&mut b, cp_info, 16);
    b.store(a, two32); // VK_COMMAND_POOL_CREATE_RESET_COMMAND_BUFFER_BIT
    let a = at_off(&mut b, cp_info, 20);
    b.store(a, q_fam32);
    let cp_out = frame(&mut b, 8);
    let rc_cp = call_c(
        &mut b,
        arg_buf,
        vk_create_cp,
        &[device, cp_info, zero64, cp_out],
    );
    let rc_cp32 = b.narrow(rc_cp, Bits::B32);
    let cp_ok = b.compare(Compare::Equal, rc_cp32, zero32);
    let (s_procs, _) = b.block(&[]);
    branch(&mut b, cp_ok, s_procs, vec![], fail_blk, vec![]);

    b.at(s_procs);
    let cmd_pool = b.load(U64, cp_out);
    let a = at_off(&mut b, ctx, OFF_VK_CMD_POOL);
    b.store(a, cmd_pool);

    let dev_fns: &[(u64, &[u8])] = &[
        (OFF_VK_CREATE_BUFFER, b"vkCreateBuffer\0"),
        (OFF_VK_DESTROY_BUFFER, b"vkDestroyBuffer\0"),
        (OFF_VK_GET_BUF_MEM_REQ, b"vkGetBufferMemoryRequirements\0"),
        (OFF_VK_ALLOC_MEM, b"vkAllocateMemory\0"),
        (OFF_VK_FREE_MEM, b"vkFreeMemory\0"),
        (OFF_VK_BIND_BUF_MEM, b"vkBindBufferMemory\0"),
        (OFF_VK_MAP_MEM, b"vkMapMemory\0"),
        (OFF_VK_UNMAP_MEM, b"vkUnmapMemory\0"),
        (OFF_VK_CREATE_SHADER, b"vkCreateShaderModule\0"),
        (OFF_VK_DESTROY_SHADER, b"vkDestroyShaderModule\0"),
        (OFF_VK_CREATE_DS_LAYOUT, b"vkCreateDescriptorSetLayout\0"),
        (OFF_VK_CREATE_PIPE_LAYOUT, b"vkCreatePipelineLayout\0"),
        (OFF_VK_CREATE_COMP_PIPE, b"vkCreateComputePipelines\0"),
        (OFF_VK_CREATE_DESC_POOL, b"vkCreateDescriptorPool\0"),
        (OFF_VK_DESTROY_DESC_POOL, b"vkDestroyDescriptorPool\0"),
        (OFF_VK_ALLOC_DESC_SETS, b"vkAllocateDescriptorSets\0"),
        (OFF_VK_UPDATE_DESC_SETS, b"vkUpdateDescriptorSets\0"),
        (OFF_VK_ALLOC_CMD_BUFS, b"vkAllocateCommandBuffers\0"),
        (OFF_VK_FREE_CMD_BUFS, b"vkFreeCommandBuffers\0"),
        (OFF_VK_BEGIN_CMD_BUF, b"vkBeginCommandBuffer\0"),
        (OFF_VK_END_CMD_BUF, b"vkEndCommandBuffer\0"),
        (OFF_VK_CMD_BIND_PIPE, b"vkCmdBindPipeline\0"),
        (OFF_VK_CMD_BIND_DS, b"vkCmdBindDescriptorSets\0"),
        (OFF_VK_CMD_DISPATCH, b"vkCmdDispatch\0"),
        (OFF_VK_QUEUE_SUBMIT, b"vkQueueSubmit\0"),
        (OFF_VK_QUEUE_WAIT_IDLE, b"vkQueueWaitIdle\0"),
    ];
    for &(off, name) in dev_fns {
        let p = vk_proc(&mut b, arg_buf, vk_get_dev_proc, device, str_buf, name);
        let addr = at_off(&mut b, ctx, off);
        b.store(addr, p);
    }

    store_off(&mut b, ctx, OFF_VK_POOL_COUNT, zero64);
    store_off(&mut b, ctx, OFF_VK_POOL_BYTES, zero64);

    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8]);

    b.at(fail_blk);
    let zero8 = b.int(Bits::B8, 0);
    b.ret(vec![zero8]);

    b.finish(&[U8])
}

/// Lazily initializes the native GPU context. Returns `ctx: Address` if ready,
/// or `0` (null address) if no GPU device is available or `SMITH_GPU_DISABLE=1`.
pub(super) fn init(is_disabled_fn: usize, init_metal_fn: usize, init_vulkan_fn: usize) -> Function {
    let mut b = Builder::new();
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let ctx_slot = at_off(&mut b, state, 8);
    let cur_u64 = b.load(U64, ctx_slot);
    let zero64 = b.int(Bits::B64, 0);
    let is_init = b.compare(Compare::LessU, zero64, cur_u64);

    let (already_blk, _) = b.block(&[]);
    let (alloc_blk, _) = b.block(&[]);
    let (check_dis_blk, _) = b.block(&[]);
    let (try_metal_blk, _) = b.block(&[]);
    let (try_vk_blk, _) = b.block(&[]);
    let (ret_ok_blk, ok_p) = b.block(&[ADDR]);
    let [ok_ctx] = ok_p[..] else { unreachable!() };
    let (ret_null_blk, _) = b.block(&[]);

    branch(&mut b, is_init, already_blk, vec![], alloc_blk, vec![]);

    b.at(already_blk);
    let existing = b.load(ADDR, ctx_slot);
    let st = b.load(U64, existing);
    let three64 = b.int(Bits::B64, 3);
    let is_ready = b.compare(Compare::LessU, st, three64);
    branch(
        &mut b,
        is_ready,
        ret_ok_blk,
        vec![existing],
        ret_null_blk,
        vec![],
    );

    b.at(alloc_blk);
    let sz = b.int(Bits::B64, CTX_SIZE);
    let ctx = b.emit(
        Op::System {
            call: System::Allocate,
            args: vec![sz],
        },
        &[ADDR],
    )[0];
    b.store(ctx_slot, ctx);
    let dis = b.call(is_disabled_fn, vec![], &[U8])[0];
    let (mark_unavail, _) = b.block(&[]);
    branch(&mut b, dis, mark_unavail, vec![], check_dis_blk, vec![]);

    b.at(check_dis_blk);
    let kind = raw(&mut b, Raw::Kind, vec![]);
    let one64 = b.int(Bits::B64, 1);
    let is_mac = b.compare(Compare::Equal, kind, one64);
    branch(&mut b, is_mac, try_metal_blk, vec![], try_vk_blk, vec![]);

    b.at(try_metal_blk);
    let mok = b.call(init_metal_fn, vec![ctx], &[U8])[0];
    let (metal_ok, _) = b.block(&[]);
    branch(&mut b, mok, metal_ok, vec![], mark_unavail, vec![]);

    b.at(metal_ok);
    b.store(ctx, one64);
    b.jump(ret_ok_blk, vec![ctx]);

    b.at(try_vk_blk);
    let vok = b.call(init_vulkan_fn, vec![ctx, kind], &[U8])[0];
    let (vk_ok, _) = b.block(&[]);
    branch(&mut b, vok, vk_ok, vec![], mark_unavail, vec![]);

    b.at(vk_ok);
    let two64 = b.int(Bits::B64, 2);
    b.store(ctx, two64);
    b.jump(ret_ok_blk, vec![ctx]);

    b.at(mark_unavail);
    let three64_2 = b.int(Bits::B64, 3);
    b.store(ctx, three64_2);
    b.jump(ret_null_blk, vec![]);

    b.at(ret_ok_blk);
    b.ret(vec![ok_ctx]);

    b.at(ret_null_blk);
    let null_a = null_addr(&mut b);
    b.ret(vec![null_a]);

    b.finish(&[ADDR])
}

/// Reports whether a hardware GPU device is available (`1`) or not (`0`).
pub(super) fn available(init_fn: usize) -> Function {
    let mut b = Builder::new();
    let ctx = b.call(init_fn, vec![], &[ADDR])[0];
    let scratch = frame(&mut b, 8);
    let ctx_u64 = addr_to_u64(&mut b, scratch, ctx);
    let zero64 = b.int(Bits::B64, 0);
    let ok = b.compare(Compare::LessU, zero64, ctx_u64);
    b.ret(vec![ok]);
    b.finish(&[U8])
}

/// Uploads `byte_len` bytes from `data_ptr` (or allocates an empty buffer when
/// `data_ptr == NULL`) into a persistent GPU buffer.
/// Returns non-zero `handle: u64` on success, or `0` in explicit `gpu.cpu()` mode.
/// Fails loudly if `gpu_cpu_depth == 0` and no GPU device is available.
pub(super) fn upload(
    init_fn: usize,
    fail_fn: usize,
    fail_metal_fn: usize,
    copy_fn: usize,
) -> Function {
    let mut b = Builder::new();
    let [data_ptr, byte_len] = b.params(&[ADDR, U64])[..] else {
        unreachable!()
    };
    let (cpu_blk, _) = b.block(&[]);
    let (gpu_blk, _) = b.block(&[]);
    let (no_dev_blk, _) = b.block(&[]);
    let (ready_blk, _) = b.block(&[]);
    let (mtl_blk, _) = b.block(&[]);
    let (vk_blk, _) = b.block(&[]);

    // Check explicit `with gpu.cpu()` depth first.
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let depth = b.load(U64, state);
    let zero64 = b.int(Bits::B64, 0);
    let in_cpu = b.compare(Compare::LessU, zero64, depth);
    branch(&mut b, in_cpu, cpu_blk, vec![], gpu_blk, vec![]);

    b.at(gpu_blk);
    let ctx = b.call(init_fn, vec![], &[ADDR])[0];
    let scratch = frame(&mut b, 8);
    let ctx_u64 = addr_to_u64(&mut b, scratch, ctx);
    let has_ctx = b.compare(Compare::LessU, zero64, ctx_u64);
    branch(&mut b, has_ctx, ready_blk, vec![], no_dev_blk, vec![]);

    b.at(no_dev_blk);
    let _ = b.call(fail_fn, vec![], &[]);
    b.jump(cpu_blk, vec![]);

    b.at(ready_blk);
    let st = b.load(U64, ctx);
    let one64 = b.int(Bits::B64, 1);
    let is_mtl = b.compare(Compare::Equal, st, one64);
    branch(&mut b, is_mtl, mtl_blk, vec![], vk_blk, vec![]);

    // === Metal upload ===
    b.at(mtl_blk);
    let arg_buf = frame(&mut b, 64);
    let device = load_off(&mut b, U64, ctx, OFF_MTL_DEVICE);
    let msg_send = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let data_u64_slot = frame(&mut b, 8);
    let data_u64 = addr_to_u64(&mut b, data_u64_slot, data_ptr);
    let is_null_data = b.compare(Compare::Equal, data_u64, zero64);
    let is_zero_len = b.compare(Compare::Equal, byte_len, zero64);
    let use_len_only = b.binary(Binary::Or, is_null_data, is_zero_len);
    let alloc_len = emit_size_class(&mut b, byte_len);

    // Scan ready pool MRU-first (backwards) for an `alloc_len` match to avoid driver allocations.
    let pool_cnt = load_off(&mut b, U64, ctx, OFF_MTL_POOL_COUNT);
    let pool_base = at_off(&mut b, ctx, OFF_MTL_POOL);
    let stride16 = b.int(Bits::B64, MTL_POOL_STRIDE);

    let (pool_loop, pp) = b.block(&[U64]);
    let [pi] = pp[..] else { unreachable!() };
    let (pool_body, _) = b.block(&[]);
    let (pool_hit, php) = b.block(&[U64]);
    let [hit_idx] = php[..] else { unreachable!() };
    let (pool_shift_loop, psp) = b.block(&[U64]);
    let [psi] = psp[..] else { unreachable!() };
    let (pool_shift_body, _) = b.block(&[]);
    let (pool_hit_done, _) = b.block(&[]);
    let (pool_copy, pcp) = b.block(&[U64]);
    let [copy_h] = pcp[..] else { unreachable!() };
    let (pool_contents_err, _) = b.block(&[]);
    let (pool_do_copy, pdp) = b.block(&[U64]);
    let [dst_u64] = pdp[..] else { unreachable!() };
    let (pool_miss, _) = b.block(&[]);
    let (mtl_len_blk, _) = b.block(&[]);
    let (mtl_new_ok, mnp) = b.block(&[U64]);
    let [new_h] = mnp[..] else { unreachable!() };
    let (mtl_check_h, mhp) = b.block(&[U64]);
    let [mtl_h] = mhp[..] else { unreachable!() };
    let (mtl_alloc_err, _) = b.block(&[]);
    let (mtl_ret_ok, _) = b.block(&[]);
    b.jump(pool_loop, vec![pool_cnt]);

    b.at(pool_loop);
    let p_more = b.compare(Compare::LessU, zero64, pi);
    branch(&mut b, p_more, pool_body, vec![], pool_miss, vec![]);

    b.at(pool_body);
    let cur_idx = b.binary(Binary::Sub, pi, one64);
    let p_ent = idx_addr(&mut b, pool_base, cur_idx, stride16);
    let p_len = load_off(&mut b, U64, p_ent, 8);
    let len_eq = b.compare(Compare::Equal, p_len, alloc_len);
    branch(
        &mut b,
        len_eq,
        pool_hit,
        vec![cur_idx],
        pool_loop,
        vec![cur_idx],
    );

    b.at(pool_hit);
    let hit_ent = idx_addr(&mut b, pool_base, hit_idx, stride16);
    let hit_h = b.load(U64, hit_ent);
    let last_idx = b.binary(Binary::Sub, pool_cnt, one64);
    store_off(&mut b, ctx, OFF_MTL_POOL_COUNT, last_idx);
    let old_pbytes = load_off(&mut b, U64, ctx, OFF_MTL_POOL_BYTES);
    let new_pbytes = b.binary(Binary::Sub, old_pbytes, alloc_len);
    store_off(&mut b, ctx, OFF_MTL_POOL_BYTES, new_pbytes);
    b.jump(pool_shift_loop, vec![hit_idx]);

    b.at(pool_shift_loop);
    let ps_more = b.compare(Compare::LessU, psi, last_idx);
    branch(
        &mut b,
        ps_more,
        pool_shift_body,
        vec![],
        pool_hit_done,
        vec![],
    );

    b.at(pool_shift_body);
    let next_psi = b.binary(Binary::Add, psi, one64);
    let ps_src = idx_addr(&mut b, pool_base, next_psi, stride16);
    let ps_dst = idx_addr(&mut b, pool_base, psi, stride16);
    let ps_h = b.load(U64, ps_src);
    let ps_l = load_off(&mut b, U64, ps_src, 8);
    b.store(ps_dst, ps_h);
    store_off(&mut b, ps_dst, 8, ps_l);
    b.jump(pool_shift_loop, vec![next_psi]);

    b.at(pool_hit_done);
    branch(
        &mut b,
        use_len_only,
        mtl_check_h,
        vec![hit_h],
        pool_copy,
        vec![hit_h],
    );

    b.at(pool_copy);
    let sel_contents = load_off(&mut b, U64, ctx, OFF_SEL_CONTENTS);
    let ptr_u64 = call_c(&mut b, arg_buf, msg_send, &[copy_h, sel_contents]);
    let null_ptr = b.compare(Compare::Equal, ptr_u64, zero64);
    branch(
        &mut b,
        null_ptr,
        pool_contents_err,
        vec![],
        pool_do_copy,
        vec![ptr_u64],
    );

    b.at(pool_contents_err);
    let err_null = b.int(Bits::B64, MTL_ERR_BUFFER_CONTENTS);
    let _ = b.call(fail_metal_fn, vec![ctx, err_null, zero64], &[]);
    b.ret(vec![zero64]);

    b.at(pool_do_copy);
    let dst_addr = u64_to_addr(&mut b, scratch, dst_u64);
    let _ = b.call(copy_fn, vec![dst_addr, data_ptr, byte_len], &[]);
    b.jump(mtl_check_h, vec![copy_h]);

    b.at(pool_miss);
    // When allocating an uninitialized GPU output buffer (`is_null_data`, no
    // CPU write to `.contents`), a size-matched buffer in `OFF_MTL_PEND` can
    // be recycled immediately: all dispatches in the open batch execute on a
    // serial `MTLComputeCommandEncoder` (`MTLDispatchTypeSerial`) with default
    // hazard tracking, so Metal orders earlier reads/writes before the new
    // dispatch writes this buffer. CPU uploads (`!is_null_data`) never touch
    // `OFF_MTL_PEND`.
    let (pend_init, _) = b.block(&[]);
    let (pend_loop, pend_p) = b.block(&[U64]);
    let [qi] = pend_p[..] else { unreachable!() };
    let (pend_body, _) = b.block(&[]);
    let (pend_hit, pend_hp) = b.block(&[ADDR]);
    let [pend_hit_ent] = pend_hp[..] else {
        unreachable!()
    };
    branch(&mut b, is_null_data, pend_init, vec![], mtl_len_blk, vec![]);

    b.at(pend_init);
    let pend_cnt = load_off(&mut b, U64, ctx, OFF_MTL_PEND_COUNT);
    let pend_base = at_off(&mut b, ctx, OFF_MTL_PEND);
    b.jump(pend_loop, vec![zero64]);

    b.at(pend_loop);
    let q_more = b.compare(Compare::LessU, qi, pend_cnt);
    branch(&mut b, q_more, pend_body, vec![], mtl_len_blk, vec![]);

    b.at(pend_body);
    let q_ent = idx_addr(&mut b, pend_base, qi, stride16);
    let q_len = load_off(&mut b, U64, q_ent, 8);
    let q_eq = b.compare(Compare::Equal, q_len, alloc_len);
    let next_qi = b.binary(Binary::Add, qi, one64);
    branch(
        &mut b,
        q_eq,
        pend_hit,
        vec![q_ent],
        pend_loop,
        vec![next_qi],
    );

    b.at(pend_hit);
    let pend_h = b.load(U64, pend_hit_ent);
    let pend_last_idx = b.binary(Binary::Sub, pend_cnt, one64);
    let pend_last_ent = idx_addr(&mut b, pend_base, pend_last_idx, stride16);
    let pend_last_h = b.load(U64, pend_last_ent);
    let pend_last_len = load_off(&mut b, U64, pend_last_ent, 8);
    b.store(pend_hit_ent, pend_last_h);
    store_off(&mut b, pend_hit_ent, 8, pend_last_len);
    store_off(&mut b, ctx, OFF_MTL_PEND_COUNT, pend_last_idx);
    b.jump(mtl_check_h, vec![pend_h]);

    b.at(mtl_len_blk);
    let sel_len = load_off(&mut b, U64, ctx, OFF_SEL_NEW_BUF_LEN);
    let h_len = call_c(
        &mut b,
        arg_buf,
        msg_send,
        &[device, sel_len, alloc_len, zero64],
    );
    let new_is_null = b.compare(Compare::Equal, h_len, zero64);
    branch(
        &mut b,
        new_is_null,
        mtl_alloc_err,
        vec![],
        mtl_new_ok,
        vec![h_len],
    );

    b.at(mtl_new_ok);
    branch(
        &mut b,
        use_len_only,
        mtl_check_h,
        vec![new_h],
        pool_copy,
        vec![new_h],
    );

    b.at(mtl_check_h);
    let is_null_h = b.compare(Compare::Equal, mtl_h, zero64);
    branch(&mut b, is_null_h, mtl_alloc_err, vec![], mtl_ret_ok, vec![]);

    b.at(mtl_alloc_err);
    let err_c = b.int(Bits::B64, MTL_ERR_BUFFER_ALLOC);
    let _ = b.call(fail_metal_fn, vec![ctx, err_c, zero64], &[]);
    b.ret(vec![zero64]);

    b.at(mtl_ret_ok);
    b.ret(vec![mtl_h]);

    // === Vulkan upload ===
    b.at(vk_blk);
    let arg_buf_v = frame(&mut b, 64);
    let vk_dev = load_off(&mut b, U64, ctx, OFF_VK_DEVICE);
    let vk_create_buf = load_off(&mut b, U64, ctx, OFF_VK_CREATE_BUFFER);
    let vk_get_req = load_off(&mut b, U64, ctx, OFF_VK_GET_BUF_MEM_REQ);
    let vk_alloc_mem = load_off(&mut b, U64, ctx, OFF_VK_ALLOC_MEM);
    let vk_bind_mem = load_off(&mut b, U64, ctx, OFF_VK_BIND_BUF_MEM);
    let vk_map_mem = load_off(&mut b, U64, ctx, OFF_VK_MAP_MEM);
    let vk_unmap_mem = load_off(&mut b, U64, ctx, OFF_VK_UNMAP_MEM);

    // Find a free slot in BUF_TABLE (0..BUF_CAP).
    let (slot_loop, sp) = b.block(&[U64]);
    let [si] = sp[..] else { unreachable!() };
    let (slot_body, _) = b.block(&[]);
    let (slot_found, sfp) = b.block(&[U64]);
    let [slot_idx] = sfp[..] else { unreachable!() };
    b.jump(slot_loop, vec![zero64]);

    b.at(slot_loop);
    let cap = b.int(Bits::B64, BUF_CAP);
    let s_more = b.compare(Compare::LessU, si, cap);
    branch(&mut b, s_more, slot_body, vec![], cpu_blk, vec![]);

    b.at(slot_body);
    let stride = b.int(Bits::B64, BUF_STRIDE);
    let off = b.binary(Binary::Mul, si, stride);
    let tbl = at_off(&mut b, ctx, OFF_BUF_TABLE);
    let ent = b.binary(Binary::Add, tbl, off);
    let used = b.load(U64, ent);
    let is_free = b.compare(Compare::Equal, used, zero64);
    let next_si = b.binary(Binary::Add, si, one64);
    branch(
        &mut b,
        is_free,
        slot_found,
        vec![si],
        slot_loop,
        vec![next_si],
    );

    b.at(slot_found);
    let buf_sz = emit_size_class(&mut b, byte_len);

    // Scan Vulkan ready pool MRU-first (backwards) for a `buf_sz` match.
    let vk_pool_cnt = load_off(&mut b, U64, ctx, OFF_VK_POOL_COUNT);
    let vk_pool_base = at_off(&mut b, ctx, OFF_VK_POOL);
    let vk_stride24 = b.int(Bits::B64, VK_POOL_STRIDE);

    let (vp_loop, vpp) = b.block(&[U64]);
    let [vi] = vpp[..] else { unreachable!() };
    let (vp_body, _) = b.block(&[]);
    let (vp_hit, vhp) = b.block(&[U64]);
    let [vhit_idx] = vhp[..] else { unreachable!() };
    let (vp_shift_loop, vsp) = b.block(&[U64]);
    let [vsi] = vsp[..] else { unreachable!() };
    let (vp_shift_body, _) = b.block(&[]);
    let (vp_miss, _) = b.block(&[]);
    let (vk_have_buf, vhb_p) = b.block(&[U64, U64]);
    let [cur_vk_buf, cur_vk_mem] = vhb_p[..] else {
        unreachable!()
    };
    b.jump(vp_loop, vec![vk_pool_cnt]);

    b.at(vp_loop);
    let vp_more = b.compare(Compare::LessU, zero64, vi);
    branch(&mut b, vp_more, vp_body, vec![], vp_miss, vec![]);

    b.at(vp_body);
    let vcur_idx = b.binary(Binary::Sub, vi, one64);
    let vp_ent = idx_addr(&mut b, vk_pool_base, vcur_idx, vk_stride24);
    let vp_len = load_off(&mut b, U64, vp_ent, 16);
    let vp_eq = b.compare(Compare::Equal, vp_len, buf_sz);
    branch(
        &mut b,
        vp_eq,
        vp_hit,
        vec![vcur_idx],
        vp_loop,
        vec![vcur_idx],
    );

    b.at(vp_hit);
    let vhit_ent = idx_addr(&mut b, vk_pool_base, vhit_idx, vk_stride24);
    let vhit_buf = b.load(U64, vhit_ent);
    let vhit_mem = load_off(&mut b, U64, vhit_ent, 8);
    let vlast_idx = b.binary(Binary::Sub, vk_pool_cnt, one64);
    store_off(&mut b, ctx, OFF_VK_POOL_COUNT, vlast_idx);
    let vold_bytes = load_off(&mut b, U64, ctx, OFF_VK_POOL_BYTES);
    let vnew_bytes = b.binary(Binary::Sub, vold_bytes, buf_sz);
    store_off(&mut b, ctx, OFF_VK_POOL_BYTES, vnew_bytes);
    b.jump(vp_shift_loop, vec![vhit_idx]);

    b.at(vp_shift_loop);
    let vs_more = b.compare(Compare::LessU, vsi, vlast_idx);
    branch(
        &mut b,
        vs_more,
        vp_shift_body,
        vec![],
        vk_have_buf,
        vec![vhit_buf, vhit_mem],
    );

    b.at(vp_shift_body);
    let next_vsi = b.binary(Binary::Add, vsi, one64);
    let vs_src = idx_addr(&mut b, vk_pool_base, next_vsi, vk_stride24);
    let vs_dst = idx_addr(&mut b, vk_pool_base, vsi, vk_stride24);
    let vs_b = b.load(U64, vs_src);
    let vs_m = load_off(&mut b, U64, vs_src, 8);
    let vs_l = load_off(&mut b, U64, vs_src, 16);
    b.store(vs_dst, vs_b);
    store_off(&mut b, vs_dst, 8, vs_m);
    store_off(&mut b, vs_dst, 16, vs_l);
    b.jump(vp_shift_loop, vec![next_vsi]);

    b.at(vp_miss);
    let bci = frame(&mut b, 56);
    zero_mem(&mut b, bci, 56);
    let stype_buf = b.int(Bits::B32, 12);
    b.store(bci, stype_buf);
    let a = at_off(&mut b, bci, 24);
    b.store(a, buf_sz);
    let usage = b.int(Bits::B32, 0x20); // VK_BUFFER_USAGE_STORAGE_BUFFER_BIT
    let a = at_off(&mut b, bci, 32);
    b.store(a, usage);

    let vk_buf_out = frame(&mut b, 8);
    let rc1 = call_c(
        &mut b,
        arg_buf_v,
        vk_create_buf,
        &[vk_dev, bci, zero64, vk_buf_out],
    );
    let zero32 = b.int(Bits::B32, 0);
    let rc1_32 = b.narrow(rc1, Bits::B32);
    let ok_cb = b.compare(Compare::Equal, rc1_32, zero32);
    let (s_req, _) = b.block(&[]);
    branch(&mut b, ok_cb, s_req, vec![], cpu_blk, vec![]);

    b.at(s_req);
    let vk_buf = b.load(U64, vk_buf_out);
    let mem_req = frame(&mut b, 24);
    let _ = call_c(&mut b, arg_buf_v, vk_get_req, &[vk_dev, vk_buf, mem_req]);
    let alloc_sz = b.load(U64, mem_req);
    let type_bits = load_off(&mut b, U32, mem_req, 16);

    // Find memory type matching type_bits & (HOST_VISIBLE | HOST_COHERENT = 6).
    let mt_count = load_off(&mut b, U64, ctx, OFF_VK_MEM_TYPE_COUNT);
    let (mt_loop, mp) = b.block(&[U64]);
    let [mi] = mp[..] else { unreachable!() };
    let (mt_body, _) = b.block(&[]);
    let (mt_ok, mfp) = b.block(&[U64]);
    let [m_idx] = mfp[..] else { unreachable!() };
    b.jump(mt_loop, vec![zero64]);

    b.at(mt_loop);
    let m_more = b.compare(Compare::LessU, mi, mt_count);
    branch(&mut b, m_more, mt_body, vec![], cpu_blk, vec![]);

    b.at(mt_body);
    let mi32 = b.narrow(mi, Bits::B32);
    let one32 = b.int(Bits::B32, 1);
    let bit = b.binary(Binary::ShiftLeft, one32, mi32);
    let bit_ok = b.binary(Binary::And, type_bits, bit);
    let has_bit = b.compare(Compare::LessU, zero32, bit_ok);
    let c4 = b.int(Bits::B64, 4);
    let m_off = b.binary(Binary::Mul, mi, c4);
    let m_base = at_off(&mut b, ctx, OFF_VK_MEM_TYPE_FLAGS);
    let m_flags = {
        let _a = b.binary(Binary::Add, m_base, m_off);
        b.load(U32, _a)
    };
    let want_flags = b.int(Bits::B32, 6); // HOST_VISIBLE | HOST_COHERENT
    let masked = b.binary(Binary::And, m_flags, want_flags);
    let flags_ok = b.compare(Compare::Equal, masked, want_flags);
    let both_ok = b.binary(Binary::And, has_bit, flags_ok);
    let next_mi = b.binary(Binary::Add, mi, one64);
    branch(&mut b, both_ok, mt_ok, vec![mi], mt_loop, vec![next_mi]);

    b.at(mt_ok);
    let mai = frame(&mut b, 32);
    zero_mem(&mut b, mai, 32);
    let stype_mai = b.int(Bits::B32, 5);
    b.store(mai, stype_mai);
    let a = at_off(&mut b, mai, 16);
    b.store(a, alloc_sz);
    let m_idx32 = b.narrow(m_idx, Bits::B32);
    let a = at_off(&mut b, mai, 24);
    b.store(a, m_idx32);

    let vk_mem_out = frame(&mut b, 8);
    let rc2 = call_c(
        &mut b,
        arg_buf_v,
        vk_alloc_mem,
        &[vk_dev, mai, zero64, vk_mem_out],
    );
    let rc2_32 = b.narrow(rc2, Bits::B32);
    let ok_am = b.compare(Compare::Equal, rc2_32, zero32);
    let (s_bind, _) = b.block(&[]);
    branch(&mut b, ok_am, s_bind, vec![], cpu_blk, vec![]);

    b.at(s_bind);
    let vk_mem = b.load(U64, vk_mem_out);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_bind_mem,
        &[vk_dev, vk_buf, vk_mem, zero64],
    );
    b.jump(vk_have_buf, vec![vk_buf, vk_mem]);

    b.at(vk_have_buf);
    // If data_ptr != NULL && byte_len > 0, map + copy + unmap.
    let d_slot = frame(&mut b, 8);
    let d_u64 = addr_to_u64(&mut b, d_slot, data_ptr);
    let has_data = b.compare(Compare::LessU, zero64, d_u64);
    let has_len = b.compare(Compare::LessU, zero64, byte_len);
    let do_copy = b.binary(Binary::And, has_data, has_len);
    let (vk_copy_blk, _) = b.block(&[]);
    let (vk_store_blk, _) = b.block(&[]);
    branch(&mut b, do_copy, vk_copy_blk, vec![], vk_store_blk, vec![]);

    b.at(vk_copy_blk);
    let mapped_out = frame(&mut b, 8);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_map_mem,
        &[vk_dev, cur_vk_mem, zero64, byte_len, zero64, mapped_out],
    );
    let mapped = b.load(ADDR, mapped_out);
    let _ = b.call(copy_fn, vec![mapped, data_ptr, byte_len], &[]);
    let _ = call_c(&mut b, arg_buf_v, vk_unmap_mem, &[vk_dev, cur_vk_mem]);
    b.jump(vk_store_blk, vec![]);

    b.at(vk_store_blk);
    let ent_off = b.binary(Binary::Mul, slot_idx, stride);
    let buf_tbl_a = at_off(&mut b, ctx, OFF_BUF_TABLE);
    let ent_a = b.binary(Binary::Add, buf_tbl_a, ent_off);
    b.store(ent_a, one64);
    store_off(&mut b, ent_a, 8, cur_vk_buf);
    store_off(&mut b, ent_a, 16, cur_vk_mem);
    store_off(&mut b, ent_a, 24, buf_sz);
    let handle = b.binary(Binary::Add, slot_idx, one64); // 1-based handle
    b.ret(vec![handle]);

    b.at(cpu_blk);
    b.ret(vec![zero64]);

    b.finish(&[U64])
}

/// Downloads `byte_len` bytes from persistent GPU buffer `handle` into `dst_ptr`.
/// If `free_after != 0`, destroys the GPU buffer after reading.
/// Returns `1` on success, `0` if `handle == 0` or in explicit `gpu.cpu()` mode.
pub(super) fn download(
    init_fn: usize,
    fail_fn: usize,
    fail_metal_fn: usize,
    flush_metal_fn: usize,
    copy_fn: usize,
) -> Function {
    let mut b = Builder::new();
    let [handle, dst_ptr, byte_len, free_after] = b.params(&[U64, ADDR, U64, U8])[..] else {
        unreachable!()
    };
    let (fail_blk, _) = b.block(&[]);
    let (check_cpu_blk, _) = b.block(&[]);
    let (gpu_blk, _) = b.block(&[]);
    let (no_dev_blk, _) = b.block(&[]);
    let (ready_blk, _) = b.block(&[]);
    let (mtl_blk, _) = b.block(&[]);
    let (vk_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, handle, zero64);
    branch(&mut b, is_zero, fail_blk, vec![], check_cpu_blk, vec![]);

    b.at(check_cpu_blk);
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let depth = b.load(U64, state);
    let in_cpu = b.compare(Compare::LessU, zero64, depth);
    branch(&mut b, in_cpu, fail_blk, vec![], gpu_blk, vec![]);

    b.at(gpu_blk);
    let ctx = b.call(init_fn, vec![], &[ADDR])[0];
    let scratch = frame(&mut b, 8);
    let ctx_u64 = addr_to_u64(&mut b, scratch, ctx);
    let has_ctx = b.compare(Compare::LessU, zero64, ctx_u64);
    branch(&mut b, has_ctx, ready_blk, vec![], no_dev_blk, vec![]);

    b.at(no_dev_blk);
    let _ = b.call(fail_fn, vec![], &[]);
    b.jump(fail_blk, vec![]);

    b.at(ready_blk);
    let st = b.load(U64, ctx);
    let one64 = b.int(Bits::B64, 1);
    let is_mtl = b.compare(Compare::Equal, st, one64);
    branch(&mut b, is_mtl, mtl_blk, vec![], vk_blk, vec![]);

    // === Metal download ===
    b.at(mtl_blk);
    let _ = b.call(flush_metal_fn, vec![ctx], &[]);
    let arg_buf = frame(&mut b, 64);
    let msg_send = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let sel_length = load_off(&mut b, U64, ctx, OFF_SEL_LENGTH);
    let buf_len = call_c(&mut b, arg_buf, msg_send, &[handle, sel_length]);
    let oob = b.compare(Compare::LessU, buf_len, byte_len);
    let (mtl_oob, _) = b.block(&[]);
    let (mtl_in_bounds, _) = b.block(&[]);
    branch(&mut b, oob, mtl_oob, vec![], mtl_in_bounds, vec![]);

    b.at(mtl_oob);
    let err_oob = b.int(Bits::B64, MTL_ERR_BUFFER_BOUNDS);
    let _ = b.call(fail_metal_fn, vec![ctx, err_oob, zero64], &[]);
    b.jump(fail_blk, vec![]);

    b.at(mtl_in_bounds);
    let sel_contents = load_off(&mut b, U64, ctx, OFF_SEL_CONTENTS);
    let ptr_u64 = call_c(&mut b, arg_buf, msg_send, &[handle, sel_contents]);
    let null_ptr = b.compare(Compare::Equal, ptr_u64, zero64);
    let (mtl_null_ptr, _) = b.block(&[]);
    let (mtl_copy_ok, _) = b.block(&[]);
    branch(&mut b, null_ptr, mtl_null_ptr, vec![], mtl_copy_ok, vec![]);

    b.at(mtl_null_ptr);
    let err_null = b.int(Bits::B64, MTL_ERR_BUFFER_CONTENTS);
    let _ = b.call(fail_metal_fn, vec![ctx, err_null, zero64], &[]);
    b.jump(fail_blk, vec![]);

    b.at(mtl_copy_ok);
    let src_addr = u64_to_addr(&mut b, scratch, ptr_u64);
    let _ = b.call(copy_fn, vec![dst_ptr, src_addr, byte_len], &[]);
    let (mtl_free, _) = b.block(&[]);
    let (mtl_done, _) = b.block(&[]);
    branch(&mut b, free_after, mtl_free, vec![], mtl_done, vec![]);

    b.at(mtl_free);
    emit_mtl_pool_push(&mut b, ctx, arg_buf, msg_send, handle, buf_len, mtl_done);

    b.at(mtl_done);
    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8]);

    // === Vulkan download ===
    b.at(vk_blk);
    let arg_buf_v = frame(&mut b, 64);
    let slot_idx = b.binary(Binary::Sub, handle, one64);
    let stride = b.int(Bits::B64, BUF_STRIDE);
    let buf_tbl_a = at_off(&mut b, ctx, OFF_BUF_TABLE);
    let ent_a = idx_addr(&mut b, buf_tbl_a, slot_idx, stride);
    let vk_buf = load_off(&mut b, U64, ent_a, 8);
    let vk_mem = load_off(&mut b, U64, ent_a, 16);
    let vk_alloc_len = load_off(&mut b, U64, ent_a, 24);
    let vk_dev = load_off(&mut b, U64, ctx, OFF_VK_DEVICE);
    let vk_map = load_off(&mut b, U64, ctx, OFF_VK_MAP_MEM);
    let vk_unmap = load_off(&mut b, U64, ctx, OFF_VK_UNMAP_MEM);

    let has_len = b.compare(Compare::LessU, zero64, byte_len);
    let (vk_copy, _) = b.block(&[]);
    let (vk_after_copy, _) = b.block(&[]);
    branch(&mut b, has_len, vk_copy, vec![], vk_after_copy, vec![]);

    b.at(vk_copy);
    let mapped_out = frame(&mut b, 8);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_map,
        &[vk_dev, vk_mem, zero64, byte_len, zero64, mapped_out],
    );
    let mapped = b.load(ADDR, mapped_out);
    let _ = b.call(copy_fn, vec![dst_ptr, mapped, byte_len], &[]);
    let _ = call_c(&mut b, arg_buf_v, vk_unmap, &[vk_dev, vk_mem]);
    b.jump(vk_after_copy, vec![]);

    b.at(vk_after_copy);
    let (vk_free, _) = b.block(&[]);
    let (vk_done, _) = b.block(&[]);
    branch(&mut b, free_after, vk_free, vec![], vk_done, vec![]);

    b.at(vk_free);
    b.store(ent_a, zero64);
    emit_vk_pool_push(
        &mut b,
        ctx,
        arg_buf_v,
        vk_buf,
        vk_mem,
        vk_alloc_len,
        vk_done,
    );

    b.at(vk_done);
    let one8_v = b.int(Bits::B8, 1);
    b.ret(vec![one8_v]);

    b.at(fail_blk);
    let zero8 = b.int(Bits::B8, 0);
    b.ret(vec![zero8]);

    b.finish(&[U8])
}

/// Frees persistent GPU buffer `handle` if non-zero.
pub(super) fn free(init_fn: usize, flush_metal_fn: usize) -> Function {
    let mut b = Builder::new();
    let [handle] = b.params(&[U64])[..] else {
        unreachable!()
    };
    let (done_blk, _) = b.block(&[]);
    let (check_cpu, _) = b.block(&[]);
    let (gpu_blk, _) = b.block(&[]);
    let (ready_blk, _) = b.block(&[]);
    let (mtl_blk, _) = b.block(&[]);
    let (vk_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, handle, zero64);
    branch(&mut b, is_zero, done_blk, vec![], check_cpu, vec![]);

    b.at(check_cpu);
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let depth = b.load(U64, state);
    let in_cpu = b.compare(Compare::LessU, zero64, depth);
    branch(&mut b, in_cpu, done_blk, vec![], gpu_blk, vec![]);

    b.at(gpu_blk);
    let ctx = b.call(init_fn, vec![], &[ADDR])[0];
    let scratch = frame(&mut b, 8);
    let ctx_u64 = addr_to_u64(&mut b, scratch, ctx);
    let has_ctx = b.compare(Compare::LessU, zero64, ctx_u64);
    branch(&mut b, has_ctx, ready_blk, vec![], done_blk, vec![]);

    b.at(ready_blk);
    let st = b.load(U64, ctx);
    let one64 = b.int(Bits::B64, 1);
    let is_mtl = b.compare(Compare::Equal, st, one64);
    branch(&mut b, is_mtl, mtl_blk, vec![], vk_blk, vec![]);

    b.at(mtl_blk);
    let arg_buf = frame(&mut b, 64);
    let msg_send = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let sel_length = load_off(&mut b, U64, ctx, OFF_SEL_LENGTH);
    let buf_len = call_c(&mut b, arg_buf, msg_send, &[handle, sel_length]);
    let batch_cmd = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_CMD);
    let inflight_cmd = load_off(&mut b, U64, ctx, OFF_MTL_INFLIGHT_CMD);
    let any_active = b.binary(Binary::Or, batch_cmd, inflight_cmd);
    let in_batch = b.compare(Compare::LessU, zero64, any_active);
    let (mtl_in_batch, _) = b.block(&[]);
    let (mtl_pend_push, _) = b.block(&[]);
    let (mtl_flush_pend, _) = b.block(&[]);
    let (mtl_ready_push, _) = b.block(&[]);
    branch(
        &mut b,
        in_batch,
        mtl_in_batch,
        vec![],
        mtl_ready_push,
        vec![],
    );

    b.at(mtl_in_batch);
    let pend_cnt = load_off(&mut b, U64, ctx, OFF_MTL_PEND_COUNT);
    let pend_cap = b.int(Bits::B64, MTL_PEND_CAP);
    let pend_room = b.compare(Compare::LessU, pend_cnt, pend_cap);
    branch(
        &mut b,
        pend_room,
        mtl_pend_push,
        vec![],
        mtl_flush_pend,
        vec![],
    );

    b.at(mtl_pend_push);
    let pend_base = at_off(&mut b, ctx, OFF_MTL_PEND);
    let stride16 = b.int(Bits::B64, MTL_POOL_STRIDE);
    let dst = idx_addr(&mut b, pend_base, pend_cnt, stride16);
    b.store(dst, handle);
    store_off(&mut b, dst, 8, buf_len);
    let next_cnt = b.binary(Binary::Add, pend_cnt, one64);
    store_off(&mut b, ctx, OFF_MTL_PEND_COUNT, next_cnt);
    b.jump(done_blk, vec![]);

    b.at(mtl_flush_pend);
    // When `OFF_MTL_PEND` is full during an active batch, flush the batch first
    // so the unretained command buffer completes before pooling/releasing `handle`.
    let _ = b.call(flush_metal_fn, vec![ctx], &[]);
    b.jump(mtl_ready_push, vec![]);

    b.at(mtl_ready_push);
    emit_mtl_pool_push(&mut b, ctx, arg_buf, msg_send, handle, buf_len, done_blk);

    b.at(vk_blk);
    let arg_buf_v = frame(&mut b, 64);
    let slot_idx = b.binary(Binary::Sub, handle, one64);
    let stride = b.int(Bits::B64, BUF_STRIDE);
    let buf_tbl_a = at_off(&mut b, ctx, OFF_BUF_TABLE);
    let ent_a = idx_addr(&mut b, buf_tbl_a, slot_idx, stride);
    let vk_buf = load_off(&mut b, U64, ent_a, 8);
    let vk_mem = load_off(&mut b, U64, ent_a, 16);
    let vk_alloc_len = load_off(&mut b, U64, ent_a, 24);
    b.store(ent_a, zero64);
    emit_vk_pool_push(
        &mut b,
        ctx,
        arg_buf_v,
        vk_buf,
        vk_mem,
        vk_alloc_len,
        done_blk,
    );

    b.at(done_blk);
    b.ret(vec![]);
    b.finish(&[])
}

/// Returns a pointer to the program's combined `[len: u32][msl_src]` datum on
/// macOS targets (patched by `target::strip_unused_gpu_blobs`), or `null` when
/// per-kernel shader blobs are used directly.
pub(super) fn shared_msl() -> Function {
    let mut b = Builder::new();
    b.cold();
    let ptr = null_addr(&mut b);
    b.ret(vec![ptr]);
    b.finish(&[ADDR])
}

/// Dispatches compiled GPU kernel `kernel_id` directly on Metal (macOS) or
/// Vulkan (Linux/Windows).
///
/// Parameters:
/// - `kernel_id: u32`
/// - `blob_ptr: Address` — points to `[spirv_len: u32][msl_len: u32][spirv_blob][msl_blob]`
/// - `bindings_ptr: Address` — array of `binding_count` 24-byte entries:
///   `[kind: u32, pad: u32, ptr_or_id: Address/u64, byte_len_or_offset: u64]`
///   (`BINDING_INLINE = 0`, `BINDING_RESIDENT = 1`, `BINDING_RESIDENT_OFFSET = 2`)
/// - `binding_count: u64`
/// - `out_mode: u32` (`OUT_INLINE = 0`, `OUT_RESIDENT = 1`, or `OUT_WORKSPACE = 2`)
/// - `out_ptr: Address` (host destination when `OUT_INLINE`, or `[ws_handle: u64, byte_offset: u64]` when `OUT_WORKSPACE`)
/// - `out_bytes: u64`
///
/// Returns `(ok: u8, out_handle: u64)`.
#[allow(clippy::too_many_arguments)]
pub(super) fn dispatch(
    init_fn: usize,
    fail_fn: usize,
    fail_metal_fn: usize,
    flush_metal_fn: usize,
    upload_fn: usize,
    download_fn: usize,
    free_fn: usize,
    copy_fn: usize,
    shared_msl_fn: usize,
) -> Function {
    let mut b = Builder::new();
    let [
        kernel_id,
        blob_ptr,
        bindings_ptr,
        binding_count,
        grid_x,
        out_mode,
        out_ptr,
        out_bytes,
    ] = b.params(&[U32, ADDR, ADDR, U64, U32, U32, ADDR, U64])[..]
    else {
        unreachable!()
    };

    let (cpu_blk, _) = b.block(&[]);
    let (gpu_blk, _) = b.block(&[]);
    let (no_dev_blk, _) = b.block(&[]);
    let (ready_blk, _) = b.block(&[]);

    // 0. Check explicit `with gpu.cpu()` depth first.
    let state = raw(&mut b, Raw::GpuState, vec![]);
    let depth = b.load(U64, state);
    let zero64 = b.int(Bits::B64, 0);
    let in_cpu = b.compare(Compare::LessU, zero64, depth);
    branch(&mut b, in_cpu, cpu_blk, vec![], gpu_blk, vec![]);

    b.at(gpu_blk);
    let ctx = b.call(init_fn, vec![], &[ADDR])[0];
    let scratch = frame(&mut b, 8);
    let ctx_u64 = addr_to_u64(&mut b, scratch, ctx);
    let has_ctx = b.compare(Compare::LessU, zero64, ctx_u64);
    branch(&mut b, has_ctx, ready_blk, vec![], no_dev_blk, vec![]);

    b.at(no_dev_blk);
    let _ = b.call(fail_fn, vec![], &[]);
    b.jump(cpu_blk, vec![]);

    // 1. Look up `kernel_id` in ctx pipeline cache; register if not found.
    b.at(ready_blk);
    let kid64 = b.widen(false, kernel_id, Bits::B64);
    let one64 = b.int(Bits::B64, 1);
    let zero32 = b.int(Bits::B32, 0);
    let one32 = b.int(Bits::B32, 1);
    let pipe_tbl = at_off(&mut b, ctx, OFF_PIPE_TABLE);
    let p_stride = b.int(Bits::B64, PIPE_STRIDE);

    let (find_loop, fp) = b.block(&[U64]);
    let [pi] = fp[..] else { unreachable!() };
    let (find_body, _) = b.block(&[]);
    let (find_check_id, _) = b.block(&[]);
    let (register_blk, reg_p) = b.block(&[ADDR]);
    let [reg_entry] = reg_p[..] else {
        unreachable!()
    };
    let (have_pipe_blk, hp) = b.block(&[ADDR]);
    let [pipe_entry] = hp[..] else { unreachable!() };
    b.jump(find_loop, vec![zero64]);

    b.at(find_loop);
    let pcap = b.int(Bits::B64, PIPE_CAP);
    let p_more = b.compare(Compare::LessU, pi, pcap);
    branch(&mut b, p_more, find_body, vec![], cpu_blk, vec![]);

    b.at(find_body);
    let p_ent = idx_addr(&mut b, pipe_tbl, pi, p_stride);
    let p_valid = b.load(U64, p_ent);
    let is_empty = b.compare(Compare::Equal, p_valid, zero64);
    branch(
        &mut b,
        is_empty,
        register_blk,
        vec![p_ent],
        find_check_id,
        vec![],
    );

    b.at(find_check_id);
    let p_kid = load_off(&mut b, U64, p_ent, 8);
    let id_eq = b.compare(Compare::Equal, p_kid, kid64);
    let next_pi = b.binary(Binary::Add, pi, one64);
    branch(
        &mut b,
        id_eq,
        have_pipe_blk,
        vec![p_ent],
        find_loop,
        vec![next_pi],
    );

    // 2. Register pipeline from embedded SPIR-V or MSL blob.
    b.at(register_blk);
    let st = b.load(U64, ctx);
    let is_mtl = b.compare(Compare::Equal, st, one64);
    let spirv_len32 = b.load(U32, blob_ptr);
    let spirv_len = b.widen(false, spirv_len32, Bits::B64);
    let spirv_ptr = at_off(&mut b, blob_ptr, 8);
    let msl_ptr = b.binary(Binary::Add, spirv_ptr, spirv_len);
    let payload = b.choose(is_mtl, msl_ptr, spirv_ptr);

    // Blob header: +0 op, +4 kid, +8 kind, +12 binding_count, +16 dx, +20 dy, +24 dz,
    // +28 lx, +32 ly, +36 lz, +40 entry_len, +44 shader_len, +48 entry, +48+entry_len shader.
    let bc32 = load_off(&mut b, U32, payload, 12);
    let bc64 = b.widen(false, bc32, Bits::B64);
    let dx = load_off(&mut b, U32, payload, 16);
    let dy = load_off(&mut b, U32, payload, 20);
    let dz = load_off(&mut b, U32, payload, 24);
    let lx = load_off(&mut b, U32, payload, 28);
    let ly = load_off(&mut b, U32, payload, 32);
    let lz = load_off(&mut b, U32, payload, 36);
    let entry_len32 = load_off(&mut b, U32, payload, 40);
    let shader_len32 = load_off(&mut b, U32, payload, 44);
    let entry_len = b.widen(false, entry_len32, Bits::B64);
    let shader_len = b.widen(false, shader_len32, Bits::B64);
    let entry_ptr = at_off(&mut b, payload, 48);
    let shader_ptr = b.binary(Binary::Add, entry_ptr, entry_len);

    let (reg_mtl, _) = b.block(&[]);
    let (reg_vk, _) = b.block(&[]);
    branch(&mut b, is_mtl, reg_mtl, vec![], reg_vk, vec![]);

    // --- Register Metal pipeline ---
    b.at(reg_mtl);
    let arg_buf_rm = frame(&mut b, 64);
    let err_slot = frame(&mut b, 8);
    let device = load_off(&mut b, U64, ctx, OFF_MTL_DEVICE);
    let msg_send = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let ar_push_rm = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_PUSH);
    let ar_pop_rm = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_POP);
    let pool_rm = call_c(&mut b, arg_buf_rm, ar_push_rm, &[]);
    let ns_cls = load_off(&mut b, U64, ctx, OFF_CLS_NSSTRING);
    let sel_alloc = load_off(&mut b, U64, ctx, OFF_SEL_ALLOC);
    let sel_init_b = load_off(&mut b, U64, ctx, OFF_SEL_INIT_BYTES);
    let sel_new_lib = load_off(&mut b, U64, ctx, OFF_SEL_NEW_LIB);
    let sel_new_fn = load_off(&mut b, U64, ctx, OFF_SEL_NEW_FN);
    let sel_new_pso = load_off(&mut b, U64, ctx, OFF_SEL_NEW_PSO);
    let sel_rel = load_off(&mut b, U64, ctx, OFF_SEL_RELEASE);
    let utf8 = b.int(Bits::B64, 4); // NSUTF8StringEncoding

    // Reuse the program's cached combined MTLLibrary if already compiled.
    let cached_lib = load_off(&mut b, U64, ctx, OFF_MTL_SHARED_LIB);
    let has_cached_lib = b.compare(Compare::LessU, zero64, cached_lib);
    let (rm_need_lib, _) = b.block(&[]);
    let (rm_use_shared, _) = b.block(&[]);
    let (rm_compile_lib, rmc_p) = b.block(&[ADDR, U64, U64]);
    let [compile_ptr, compile_len, is_shared_lib] = rmc_p[..] else {
        unreachable!()
    };
    let (rm_fn, rmf_p) = b.block(&[U64, U64]);
    let [lib_obj, release_lib] = rmf_p[..] else {
        unreachable!()
    };
    branch(
        &mut b,
        has_cached_lib,
        rm_fn,
        vec![cached_lib, zero64],
        rm_need_lib,
        vec![],
    );

    b.at(rm_need_lib);
    let shared_ptr = b.call(shared_msl_fn, vec![], &[ADDR])[0];
    let shared_u64 = addr_to_u64(&mut b, scratch, shared_ptr);
    let has_shared = b.compare(Compare::LessU, zero64, shared_u64);
    branch(
        &mut b,
        has_shared,
        rm_use_shared,
        vec![],
        rm_compile_lib,
        vec![shader_ptr, shader_len, zero64],
    );

    b.at(rm_use_shared);
    let shared_len32 = b.load(U32, shared_ptr);
    let shared_len = b.widen(false, shared_len32, Bits::B64);
    let shared_src = at_off(&mut b, shared_ptr, 4);
    b.jump(rm_compile_lib, vec![shared_src, shared_len, one64]);

    b.at(rm_compile_lib);
    // On non-Apple7 Metal GPUs (e.g. Intel Macs), prepend
    // `#define SMITH_NO_SIMDGROUP_MATRIX 1\n` so tiled GEMM shaders compile
    // their scalar fallback instead of referencing `simdgroup_float8x8`.
    let simd_ok = load_off(&mut b, U64, ctx, OFF_MTL_SIMDGROUP);
    let has_simd = b.compare(Compare::LessU, zero64, simd_ok);
    let (rm_no_simd, _) = b.block(&[]);
    let (rm_have_src, rmp) = b.block(&[ADDR, U64]);
    let [eff_ptr, eff_len] = rmp[..] else {
        unreachable!()
    };
    branch(
        &mut b,
        has_simd,
        rm_have_src,
        vec![compile_ptr, compile_len],
        rm_no_simd,
        vec![],
    );

    b.at(rm_no_simd);
    const NO_SIMD_PREFIX: &[u8] = b"#define SMITH_NO_SIMDGROUP_MATRIX 1\n";
    let prefix_len = b.int(Bits::B64, NO_SIMD_PREFIX.len() as u64);
    let total_len = b.binary(Binary::Add, prefix_len, compile_len);
    let tmp_buf = b.emit(
        Op::System {
            call: System::Allocate,
            args: vec![total_len],
        },
        &[ADDR],
    )[0];
    store_bytes(&mut b, tmp_buf, NO_SIMD_PREFIX);
    let dst_body = at_off(&mut b, tmp_buf, NO_SIMD_PREFIX.len() as u64);
    let _ = b.call(copy_fn, vec![dst_body, compile_ptr, compile_len], &[]);
    b.jump(rm_have_src, vec![tmp_buf, total_len]);

    b.at(rm_have_src);
    let src_alloc = call_c(&mut b, arg_buf_rm, msg_send, &[ns_cls, sel_alloc]);
    let src_ns = call_c(
        &mut b,
        arg_buf_rm,
        msg_send,
        &[src_alloc, sel_init_b, eff_ptr, eff_len, utf8],
    );
    b.store(err_slot, zero64);
    let lib = call_c(
        &mut b,
        arg_buf_rm,
        msg_send,
        &[device, sel_new_lib, src_ns, zero64, err_slot],
    );
    let _ = call_c(&mut b, arg_buf_rm, msg_send, &[src_ns, sel_rel]);
    let no_lib = b.compare(Compare::Equal, lib, zero64);
    let (rm_lib_err, _) = b.block(&[]);
    let (rm_lib_ok, _) = b.block(&[]);
    branch(&mut b, no_lib, rm_lib_err, vec![], rm_lib_ok, vec![]);

    b.at(rm_lib_err);
    let lib_err_obj = b.load(U64, err_slot);
    let err_c_lib = b.int(Bits::B64, MTL_ERR_SHADER_COMPILE);
    let _ = b.call(fail_metal_fn, vec![ctx, err_c_lib, lib_err_obj], &[]);
    b.jump(cpu_blk, vec![]);

    b.at(rm_lib_ok);
    let cache_it = b.compare(Compare::LessU, zero64, is_shared_lib);
    let (rm_cache_lib, _) = b.block(&[]);
    branch(
        &mut b,
        cache_it,
        rm_cache_lib,
        vec![],
        rm_fn,
        vec![lib, one64],
    );

    b.at(rm_cache_lib);
    store_off(&mut b, ctx, OFF_MTL_SHARED_LIB, lib);
    b.jump(rm_fn, vec![lib, zero64]);

    b.at(rm_fn);
    let ent_alloc = call_c(&mut b, arg_buf_rm, msg_send, &[ns_cls, sel_alloc]);
    let ent_ns = call_c(
        &mut b,
        arg_buf_rm,
        msg_send,
        &[ent_alloc, sel_init_b, entry_ptr, entry_len, utf8],
    );
    let fn_obj = call_c(&mut b, arg_buf_rm, msg_send, &[lib_obj, sel_new_fn, ent_ns]);
    let _ = call_c(&mut b, arg_buf_rm, msg_send, &[ent_ns, sel_rel]);
    let do_rel_lib = b.compare(Compare::LessU, zero64, release_lib);
    let (rm_rel_lib, _) = b.block(&[]);
    let (rm_check_fn, _) = b.block(&[]);
    branch(&mut b, do_rel_lib, rm_rel_lib, vec![], rm_check_fn, vec![]);

    b.at(rm_rel_lib);
    let _ = call_c(&mut b, arg_buf_rm, msg_send, &[lib_obj, sel_rel]);
    b.jump(rm_check_fn, vec![]);

    b.at(rm_check_fn);
    let no_fn = b.compare(Compare::Equal, fn_obj, zero64);
    let (rm_fn_err, _) = b.block(&[]);
    let (rm_pso, _) = b.block(&[]);
    branch(&mut b, no_fn, rm_fn_err, vec![], rm_pso, vec![]);

    b.at(rm_fn_err);
    let err_c_fn = b.int(Bits::B64, MTL_ERR_ENTRY_NOT_FOUND);
    let _ = b.call(fail_metal_fn, vec![ctx, err_c_fn, zero64], &[]);
    b.jump(cpu_blk, vec![]);

    b.at(rm_pso);
    b.store(err_slot, zero64);
    let pso = call_c(
        &mut b,
        arg_buf_rm,
        msg_send,
        &[device, sel_new_pso, fn_obj, err_slot],
    );
    let _ = call_c(&mut b, arg_buf_rm, msg_send, &[fn_obj, sel_rel]);
    let no_pso = b.compare(Compare::Equal, pso, zero64);
    let (rm_pso_err, _) = b.block(&[]);
    let (rm_save, _) = b.block(&[]);
    branch(&mut b, no_pso, rm_pso_err, vec![], rm_save, vec![]);

    b.at(rm_pso_err);
    let pso_err_obj = b.load(U64, err_slot);
    let err_c_pso = b.int(Bits::B64, MTL_ERR_PIPELINE_CREATE);
    let _ = b.call(fail_metal_fn, vec![ctx, err_c_pso, pso_err_obj], &[]);
    b.jump(cpu_blk, vec![]);

    b.at(rm_save);
    let _ = call_c(&mut b, arg_buf_rm, ar_pop_rm, &[pool_rm]);
    b.store(reg_entry, one64);
    store_off(&mut b, reg_entry, 8, kid64);
    store_off(&mut b, reg_entry, 16, pso);
    store_off(&mut b, reg_entry, 40, bc64);
    store_off(&mut b, reg_entry, 48, dx);
    store_off(&mut b, reg_entry, 52, dy);
    store_off(&mut b, reg_entry, 56, dz);
    store_off(&mut b, reg_entry, 60, lx);
    store_off(&mut b, reg_entry, 64, ly);
    store_off(&mut b, reg_entry, 68, lz);
    b.jump(have_pipe_blk, vec![reg_entry]);

    // --- Register Vulkan pipeline ---
    b.at(reg_vk);
    let arg_buf_rv = frame(&mut b, 64);
    let vk_dev = load_off(&mut b, U64, ctx, OFF_VK_DEVICE);
    let vk_create_sh = load_off(&mut b, U64, ctx, OFF_VK_CREATE_SHADER);
    let vk_destroy_sh = load_off(&mut b, U64, ctx, OFF_VK_DESTROY_SHADER);
    let vk_create_dsl = load_off(&mut b, U64, ctx, OFF_VK_CREATE_DS_LAYOUT);
    let vk_create_pl = load_off(&mut b, U64, ctx, OFF_VK_CREATE_PIPE_LAYOUT);
    let vk_create_cp = load_off(&mut b, U64, ctx, OFF_VK_CREATE_COMP_PIPE);

    let smci = frame(&mut b, 40);
    zero_mem(&mut b, smci, 40);
    {
        let _v = b.int(Bits::B32, 16);
        b.store(smci, _v);
    } // VK_STRUCTURE_TYPE_SHADER_MODULE_CREATE_INFO
    store_off(&mut b, smci, 24, shader_len);
    store_off(&mut b, smci, 32, shader_ptr);
    let sh_out = frame(&mut b, 8);
    let rc_sh = call_c(
        &mut b,
        arg_buf_rv,
        vk_create_sh,
        &[vk_dev, smci, zero64, sh_out],
    );
    let ok_sh = {
        let _v = b.narrow(rc_sh, Bits::B32);
        b.compare(Compare::Equal, _v, zero32)
    };
    let (rv_dsl, _) = b.block(&[]);
    branch(&mut b, ok_sh, rv_dsl, vec![], cpu_blk, vec![]);

    b.at(rv_dsl);
    let shader_mod = b.load(U64, sh_out);
    // Up to 32 storage buffer bindings (32 * 24 = 768 bytes).
    let dsl_bindings = frame(&mut b, 768);
    let (dsl_loop, dlp) = b.block(&[U64]);
    let [di] = dlp[..] else { unreachable!() };
    let (dsl_body, _) = b.block(&[]);
    let (dsl_done, _) = b.block(&[]);
    b.jump(dsl_loop, vec![zero64]);

    b.at(dsl_loop);
    let d_more = b.compare(Compare::LessU, di, bc64);
    branch(&mut b, d_more, dsl_body, vec![], dsl_done, vec![]);

    b.at(dsl_body);
    let c24 = b.int(Bits::B64, 24);
    let b_a = idx_addr(&mut b, dsl_bindings, di, c24);
    {
        let _v = b.narrow(di, Bits::B32);
        b.store(b_a, _v);
    }
    {
        let _v = b.int(Bits::B32, 7);
        store_off(&mut b, b_a, 4, _v);
    }; // STORAGE_BUFFER
    store_off(&mut b, b_a, 8, one32);
    {
        let _v = b.int(Bits::B32, 0x20);
        store_off(&mut b, b_a, 12, _v);
    }; // COMPUTE_BIT
    store_off(&mut b, b_a, 16, zero64);
    {
        let _n = b.binary(Binary::Add, di, one64);
        b.jump(dsl_loop, vec![_n]);
    }

    b.at(dsl_done);
    let dslci = frame(&mut b, 32);
    zero_mem(&mut b, dslci, 32);
    {
        let _v = b.int(Bits::B32, 32);
        b.store(dslci, _v);
    }
    store_off(&mut b, dslci, 20, bc32);
    store_off(&mut b, dslci, 24, dsl_bindings);
    let dsl_out = frame(&mut b, 8);
    let _ = call_c(
        &mut b,
        arg_buf_rv,
        vk_create_dsl,
        &[vk_dev, dslci, zero64, dsl_out],
    );
    let ds_layout = b.load(U64, dsl_out);

    let plci = frame(&mut b, 48);
    zero_mem(&mut b, plci, 48);
    {
        let _v = b.int(Bits::B32, 30);
        b.store(plci, _v);
    }
    store_off(&mut b, plci, 20, one32);
    store_off(&mut b, plci, 24, dsl_out);
    let pl_out = frame(&mut b, 8);
    let _ = call_c(
        &mut b,
        arg_buf_rv,
        vk_create_pl,
        &[vk_dev, plci, zero64, pl_out],
    );
    let pipe_layout = b.load(U64, pl_out);

    let main_str = frame(&mut b, 8);
    store_bytes(&mut b, main_str, b"main\0");
    let cpci = frame(&mut b, 96);
    zero_mem(&mut b, cpci, 96);
    {
        let _v = b.int(Bits::B32, 29);
        b.store(cpci, _v);
    } // VK_STRUCTURE_TYPE_COMPUTE_PIPELINE_CREATE_INFO
    {
        let _v = b.int(Bits::B32, 18);
        store_off(&mut b, cpci, 24, _v);
    }; // SHADER_STAGE
    {
        let _v = b.int(Bits::B32, 0x20);
        store_off(&mut b, cpci, 44, _v);
    }; // COMPUTE_BIT
    store_off(&mut b, cpci, 48, shader_mod);
    store_off(&mut b, cpci, 56, main_str);
    store_off(&mut b, cpci, 72, pipe_layout);
    let neg_one = b.int(Bits::B32, (-1i32) as u64);
    store_off(&mut b, cpci, 88, neg_one);

    let pipe_out = frame(&mut b, 8);
    let rc_cp = call_c(
        &mut b,
        arg_buf_rv,
        vk_create_cp,
        &[vk_dev, zero64, one64, cpci, zero64, pipe_out],
    );
    let _ = call_c(
        &mut b,
        arg_buf_rv,
        vk_destroy_sh,
        &[vk_dev, shader_mod, zero64],
    );
    let ok_cp = {
        let _v = b.narrow(rc_cp, Bits::B32);
        b.compare(Compare::Equal, _v, zero32)
    };
    let (rv_save, _) = b.block(&[]);
    branch(&mut b, ok_cp, rv_save, vec![], cpu_blk, vec![]);

    b.at(rv_save);
    let vk_pipe = b.load(U64, pipe_out);
    b.store(reg_entry, one64);
    store_off(&mut b, reg_entry, 8, kid64);
    store_off(&mut b, reg_entry, 16, vk_pipe);
    store_off(&mut b, reg_entry, 24, pipe_layout);
    store_off(&mut b, reg_entry, 32, ds_layout);
    store_off(&mut b, reg_entry, 40, bc64);
    store_off(&mut b, reg_entry, 48, dx);
    store_off(&mut b, reg_entry, 52, dy);
    store_off(&mut b, reg_entry, 56, dz);
    b.jump(have_pipe_blk, vec![reg_entry]);

    // 3. Prepare input buffer handles (uploading inline inputs as temps) and output buffer.
    b.at(have_pipe_blk);
    let st_prep = b.load(U64, ctx);
    let is_mtl_prep = b.compare(Compare::Equal, st_prep, one64);
    let max_set_bytes = b.int(Bits::B64, MTL_SET_BYTES_MAX + 1);
    let c24_2 = b.int(Bits::B64, 24);
    let c8 = b.int(Bits::B64, 8);
    // Up to 32 input handles + 32 is_temp flags + 32 byte offsets on stack.
    let in_handles = frame(&mut b, 256); // 32 * 8
    let in_is_temp = frame(&mut b, 256); // 32 * 8
    let in_offsets = frame(&mut b, 256); // 32 * 8
    let (prep_loop, pp) = b.block(&[U64]);
    let [bi] = pp[..] else { unreachable!() };
    let (prep_body, _) = b.block(&[]);
    let (prep_res, _) = b.block(&[]);
    let (prep_check_off, _) = b.block(&[]);
    let (prep_res_off, _) = b.block(&[]);
    let (prep_inl, _) = b.block(&[]);
    let (prep_inl_bytes, _) = b.block(&[]);
    let (prep_inl_upload, _) = b.block(&[]);
    let (prep_done, _) = b.block(&[]);
    let (prep_out_ws, _) = b.block(&[]);
    let (prep_out_alloc, _) = b.block(&[]);
    let (prep_out_ready, por_p) = b.block(&[U64, U64]);
    let [out_handle, out_offset] = por_p[..] else {
        unreachable!()
    };
    b.jump(prep_loop, vec![zero64]);

    b.at(prep_loop);
    let b_more = b.compare(Compare::LessU, bi, binding_count);
    branch(&mut b, b_more, prep_body, vec![], prep_done, vec![]);

    b.at(prep_body);
    let b_ent = idx_addr(&mut b, bindings_ptr, bi, c24_2);
    let b_kind = b.load(U32, b_ent);
    let res_k = b.int(Bits::B32, u64::from(BINDING_RESIDENT));
    let is_res = b.compare(Compare::Equal, b_kind, res_k);
    branch(&mut b, is_res, prep_res, vec![], prep_check_off, vec![]);

    b.at(prep_check_off);
    let res_off_k = b.int(Bits::B32, u64::from(BINDING_RESIDENT_OFFSET));
    let is_res_off = b.compare(Compare::Equal, b_kind, res_off_k);
    branch(&mut b, is_res_off, prep_res_off, vec![], prep_inl, vec![]);

    b.at(prep_res);
    let rid = load_off(&mut b, U64, b_ent, 8);
    let h_slot = idx_addr(&mut b, in_handles, bi, c8);
    let t_slot = idx_addr(&mut b, in_is_temp, bi, c8);
    let o_slot = idx_addr(&mut b, in_offsets, bi, c8);
    b.store(h_slot, rid);
    b.store(t_slot, zero64);
    b.store(o_slot, zero64);
    {
        let _n = b.binary(Binary::Add, bi, one64);
        b.jump(prep_loop, vec![_n]);
    }

    b.at(prep_res_off);
    let rid_o = load_off(&mut b, U64, b_ent, 8);
    let roff = load_off(&mut b, U64, b_ent, 16);
    let h_slot_o = idx_addr(&mut b, in_handles, bi, c8);
    let t_slot_o = idx_addr(&mut b, in_is_temp, bi, c8);
    let o_slot_o = idx_addr(&mut b, in_offsets, bi, c8);
    b.store(h_slot_o, rid_o);
    b.store(t_slot_o, zero64);
    b.store(o_slot_o, roff);
    {
        let _n = b.binary(Binary::Add, bi, one64);
        b.jump(prep_loop, vec![_n]);
    }

    b.at(prep_inl);
    let d_u64 = load_off(&mut b, U64, b_ent, 8);
    let d_len = load_off(&mut b, U64, b_ent, 16);
    // On Metal, inline inputs up to 4096 bytes bind directly via
    // `setBytes:length:atIndex:` with zero MTLBuffer allocation or pooling.
    let has_d_ptr = b.compare(Compare::LessU, zero64, d_u64);
    let has_d_len = b.compare(Compare::LessU, zero64, d_len);
    let fits_bytes = b.compare(Compare::LessU, d_len, max_set_bytes);
    let ok_ptr_len = b.binary(Binary::And, has_d_ptr, has_d_len);
    let ok_inline_sz = b.binary(Binary::And, ok_ptr_len, fits_bytes);
    let use_set_bytes = b.binary(Binary::And, is_mtl_prep, ok_inline_sz);
    branch(
        &mut b,
        use_set_bytes,
        prep_inl_bytes,
        vec![],
        prep_inl_upload,
        vec![],
    );

    b.at(prep_inl_bytes);
    let h_slot_b = idx_addr(&mut b, in_handles, bi, c8);
    let t_slot_b = idx_addr(&mut b, in_is_temp, bi, c8);
    let o_slot_b = idx_addr(&mut b, in_offsets, bi, c8);
    b.store(h_slot_b, zero64);
    b.store(t_slot_b, zero64);
    b.store(o_slot_b, zero64);
    {
        let _n = b.binary(Binary::Add, bi, one64);
        b.jump(prep_loop, vec![_n]);
    }

    b.at(prep_inl_upload);
    let d_addr = load_off(&mut b, ADDR, b_ent, 8);
    let th = b.call(upload_fn, vec![d_addr, d_len], &[U64])[0];
    let h_slot2 = idx_addr(&mut b, in_handles, bi, c8);
    let t_slot2 = idx_addr(&mut b, in_is_temp, bi, c8);
    let o_slot2 = idx_addr(&mut b, in_offsets, bi, c8);
    b.store(h_slot2, th);
    b.store(t_slot2, one64);
    b.store(o_slot2, zero64);
    {
        let _n = b.binary(Binary::Add, bi, one64);
        b.jump(prep_loop, vec![_n]);
    }

    // Prepare output buffer: reuse pre-allocated static workspace slice when
    // `out_mode == OUT_WORKSPACE`, otherwise allocate/pop from the buffer pool.
    b.at(prep_done);
    let out_ws_k = b.int(Bits::B32, u64::from(OUT_WORKSPACE));
    let is_out_ws = b.compare(Compare::Equal, out_mode, out_ws_k);
    branch(
        &mut b,
        is_out_ws,
        prep_out_ws,
        vec![],
        prep_out_alloc,
        vec![],
    );

    b.at(prep_out_ws);
    let ws_h = load_off(&mut b, U64, out_ptr, 0);
    let ws_off = load_off(&mut b, U64, out_ptr, 8);
    b.jump(prep_out_ready, vec![ws_h, ws_off]);

    b.at(prep_out_alloc);
    let null_a = null_addr(&mut b);
    let alloc_out_h = b.call(upload_fn, vec![null_a, out_bytes], &[U64])[0];
    b.jump(prep_out_ready, vec![alloc_out_h, zero64]);

    b.at(prep_out_ready);
    let (disp_mtl, _) = b.block(&[]);
    let (disp_vk, _) = b.block(&[]);
    let (cleanup_blk, cl_ok_p) = b.block(&[U8]);
    let [cl_ok] = cl_ok_p[..] else { unreachable!() };
    branch(&mut b, is_mtl_prep, disp_mtl, vec![], disp_vk, vec![]);

    // === 4a. Metal dispatch (batched command buffer + compute encoder) ===
    b.at(disp_mtl);
    let arg_buf_m = frame(&mut b, 64);
    let msg_send_m = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let ar_push_m = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_PUSH);
    let ar_pop_m = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_POP);
    let sel_spso = load_off(&mut b, U64, ctx, OFF_SEL_SET_PSO);
    let sel_sbuf = load_off(&mut b, U64, ctx, OFF_SEL_SET_BUF);
    let sel_sbytes = load_off(&mut b, U64, ctx, OFF_SEL_SET_BYTES);
    let sel_disp = load_off(&mut b, U64, ctx, OFF_SEL_DISPATCH);

    let out_null = b.compare(Compare::Equal, out_handle, zero64);
    let (dm_out_err, _) = b.block(&[]);
    let (dm_check_batch, _) = b.block(&[]);
    let (dm_open_batch, _) = b.block(&[]);
    let (dm_cmd_err, _) = b.block(&[]);
    let (dm_enc_blk, dm_enc_p) = b.block(&[U64, U64]);
    let [dm_pool, dm_cmd] = dm_enc_p[..] else {
        unreachable!()
    };
    let (dm_enc_err, _) = b.block(&[]);
    let (dm_save_batch, dm_save_p) = b.block(&[U64]);
    let [dm_new_enc] = dm_save_p[..] else {
        unreachable!()
    };
    let (dm_reuse_batch, _) = b.block(&[]);
    let (dm_bind_blk, dm_bind_p) = b.block(&[U64]);
    let [enc] = dm_bind_p[..] else { unreachable!() };
    branch(&mut b, out_null, dm_out_err, vec![], dm_check_batch, vec![]);

    b.at(dm_out_err);
    let err_out = b.int(Bits::B64, MTL_ERR_BUFFER_ALLOC);
    let _ = b.call(fail_metal_fn, vec![ctx, err_out, zero64], &[]);
    let zero8_m0 = b.int(Bits::B8, 0);
    b.jump(cleanup_blk, vec![zero8_m0]);

    b.at(dm_check_batch);
    let cur_cmd = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_CMD);
    let no_batch = b.compare(Compare::Equal, cur_cmd, zero64);
    branch(
        &mut b,
        no_batch,
        dm_open_batch,
        vec![],
        dm_reuse_batch,
        vec![],
    );

    b.at(dm_open_batch);
    let queue_m = load_off(&mut b, U64, ctx, OFF_MTL_QUEUE);
    let sel_cb = load_off(&mut b, U64, ctx, OFF_SEL_CMD_BUF);
    let sel_ce = load_off(&mut b, U64, ctx, OFF_SEL_COMP_ENC);
    let sel_ret = load_off(&mut b, U64, ctx, OFF_SEL_RETAIN);
    let pool = call_c(&mut b, arg_buf_m, ar_push_m, &[]);
    let cmd = call_c(&mut b, arg_buf_m, msg_send_m, &[queue_m, sel_cb]);
    let cmd_null = b.compare(Compare::Equal, cmd, zero64);
    branch(
        &mut b,
        cmd_null,
        dm_cmd_err,
        vec![],
        dm_enc_blk,
        vec![pool, cmd],
    );

    b.at(dm_cmd_err);
    let err_cb = b.int(Bits::B64, MTL_ERR_CMD_BUF);
    let _ = b.call(fail_metal_fn, vec![ctx, err_cb, zero64], &[]);
    let zero8_m1 = b.int(Bits::B8, 0);
    b.jump(cleanup_blk, vec![zero8_m1]);

    b.at(dm_enc_blk);
    let _ = call_c(&mut b, arg_buf_m, msg_send_m, &[dm_cmd, sel_ret]);
    let new_enc = call_c(&mut b, arg_buf_m, msg_send_m, &[dm_cmd, sel_ce]);
    let enc_null = b.compare(Compare::Equal, new_enc, zero64);
    branch(
        &mut b,
        enc_null,
        dm_enc_err,
        vec![],
        dm_save_batch,
        vec![new_enc],
    );

    b.at(dm_enc_err);
    let err_ce = b.int(Bits::B64, MTL_ERR_ENCODER);
    let _ = b.call(fail_metal_fn, vec![ctx, err_ce, zero64], &[]);
    let zero8_m2 = b.int(Bits::B8, 0);
    b.jump(cleanup_blk, vec![zero8_m2]);

    b.at(dm_save_batch);
    let _ = call_c(&mut b, arg_buf_m, msg_send_m, &[dm_new_enc, sel_ret]);
    let _ = call_c(&mut b, arg_buf_m, ar_pop_m, &[dm_pool]);
    store_off(&mut b, ctx, OFF_MTL_BATCH_CMD, dm_cmd);
    store_off(&mut b, ctx, OFF_MTL_BATCH_ENC, dm_new_enc);
    store_off(&mut b, ctx, OFF_MTL_BATCH_COUNT, zero64);
    b.jump(dm_bind_blk, vec![dm_new_enc]);

    b.at(dm_reuse_batch);
    let prev_enc = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_ENC);
    b.jump(dm_bind_blk, vec![prev_enc]);

    b.at(dm_bind_blk);
    let bind_pool = call_c(&mut b, arg_buf_m, ar_push_m, &[]);
    let pso_m = load_off(&mut b, U64, pipe_entry, 16);
    let _ = call_c(&mut b, arg_buf_m, msg_send_m, &[enc, sel_spso, pso_m]);

    // Bind input buffers 0..binding_count (inline <= 4096 B via setBytes).
    let (mb_loop, mbp) = b.block(&[U64]);
    let [mbi] = mbp[..] else { unreachable!() };
    let (mb_body, _) = b.block(&[]);
    let (mb_bh_zero, _) = b.block(&[]);
    let (mb_check_bytes, _) = b.block(&[]);
    let (mb_set_bytes, _) = b.block(&[]);
    let (mb_bh_err, _) = b.block(&[]);
    let (mb_bh_ok, _) = b.block(&[]);
    let (mb_done, _) = b.block(&[]);
    b.jump(mb_loop, vec![zero64]);

    b.at(mb_loop);
    let mb_more = b.compare(Compare::LessU, mbi, binding_count);
    branch(&mut b, mb_more, mb_body, vec![], mb_done, vec![]);

    b.at(mb_body);
    let bh = {
        let _a = idx_addr(&mut b, in_handles, mbi, c8);
        b.load(U64, _a)
    };
    let bh_null = b.compare(Compare::Equal, bh, zero64);
    branch(&mut b, bh_null, mb_bh_zero, vec![], mb_bh_ok, vec![]);

    b.at(mb_bh_zero);
    let b_ent_m = idx_addr(&mut b, bindings_ptr, mbi, c24_2);
    let b_kind_m = b.load(U32, b_ent_m);
    let res_k_m = b.int(Bits::B32, u64::from(BINDING_RESIDENT));
    let res_off_k_m = b.int(Bits::B32, u64::from(BINDING_RESIDENT_OFFSET));
    let is_res_m0 = b.compare(Compare::Equal, b_kind_m, res_k_m);
    let is_res_m1 = b.compare(Compare::Equal, b_kind_m, res_off_k_m);
    let is_res_m = b.binary(Binary::Or, is_res_m0, is_res_m1);
    branch(&mut b, is_res_m, mb_bh_err, vec![], mb_check_bytes, vec![]);

    b.at(mb_check_bytes);
    let d_u64_m = load_off(&mut b, U64, b_ent_m, 8);
    let d_len_m = load_off(&mut b, U64, b_ent_m, 16);
    let ok_p_m = b.compare(Compare::LessU, zero64, d_u64_m);
    let ok_l1_m = b.compare(Compare::LessU, zero64, d_len_m);
    let ok_l2_m = b.compare(Compare::LessU, d_len_m, max_set_bytes);
    let ok_pl_m = b.binary(Binary::And, ok_p_m, ok_l1_m);
    let ok_bytes_m = b.binary(Binary::And, ok_pl_m, ok_l2_m);
    branch(&mut b, ok_bytes_m, mb_set_bytes, vec![], mb_bh_err, vec![]);

    b.at(mb_set_bytes);
    let _ = call_c(
        &mut b,
        arg_buf_m,
        msg_send_m,
        &[enc, sel_sbytes, d_u64_m, d_len_m, mbi],
    );
    {
        let _n = b.binary(Binary::Add, mbi, one64);
        b.jump(mb_loop, vec![_n]);
    }

    b.at(mb_bh_err);
    let _ = call_c(&mut b, arg_buf_m, ar_pop_m, &[bind_pool]);
    let err_in = b.int(Bits::B64, MTL_ERR_BUFFER_ALLOC);
    let _ = b.call(fail_metal_fn, vec![ctx, err_in, zero64], &[]);
    let zero8_m3 = b.int(Bits::B8, 0);
    b.jump(cleanup_blk, vec![zero8_m3]);

    b.at(mb_bh_ok);
    let bh_off = {
        let _a = idx_addr(&mut b, in_offsets, mbi, c8);
        b.load(U64, _a)
    };
    let _ = call_c(
        &mut b,
        arg_buf_m,
        msg_send_m,
        &[enc, sel_sbuf, bh, bh_off, mbi],
    );
    {
        let _n = b.binary(Binary::Add, mbi, one64);
        b.jump(mb_loop, vec![_n]);
    }

    b.at(mb_done);
    // Bind output buffer at index `binding_count` (with static workspace offset when OUT_WORKSPACE).
    let _ = call_c(
        &mut b,
        arg_buf_m,
        msg_send_m,
        &[enc, sel_sbuf, out_handle, out_offset, binding_count],
    );

    let sizes = frame(&mut b, 48);
    let mdx = {
        let static_dx = load_off(&mut b, U32, pipe_entry, 48);
        let has_dyn_gx = b.compare(Compare::LessU, zero32, grid_x);
        let eff_dx = b.choose(has_dyn_gx, grid_x, static_dx);
        b.widen(false, eff_dx, Bits::B64)
    };
    let mdy = {
        let _v = load_off(&mut b, U32, pipe_entry, 52);
        b.widen(false, _v, Bits::B64)
    };
    let mdz = {
        let _v = load_off(&mut b, U32, pipe_entry, 56);
        b.widen(false, _v, Bits::B64)
    };
    let mlx = {
        let _v = load_off(&mut b, U32, pipe_entry, 60);
        b.widen(false, _v, Bits::B64)
    };
    let mly = {
        let _v = load_off(&mut b, U32, pipe_entry, 64);
        b.widen(false, _v, Bits::B64)
    };
    let mlz = {
        let _v = load_off(&mut b, U32, pipe_entry, 68);
        b.widen(false, _v, Bits::B64)
    };
    b.store(sizes, mdx);
    store_off(&mut b, sizes, 8, mdy);
    store_off(&mut b, sizes, 16, mdz);
    store_off(&mut b, sizes, 24, mlx);
    store_off(&mut b, sizes, 32, mly);
    store_off(&mut b, sizes, 40, mlz);
    let _ = raw(
        &mut b,
        Raw::GpuMtlDispatch,
        vec![msg_send_m, enc, sel_disp, sizes],
    );

    // Flush automatically once the batch reaches `MTL_BATCH_MAX` so retained
    // temporary buffers do not accumulate across long resident loops.
    let prev_cnt = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_COUNT);
    let next_cnt = b.binary(Binary::Add, prev_cnt, one64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_COUNT, next_cnt);
    let batch_cap = b.int(Bits::B64, MTL_BATCH_MAX);
    let under_cap = b.compare(Compare::LessU, next_cnt, batch_cap);
    let (dm_flush_cap, _) = b.block(&[]);
    let (dm_done_ok, _) = b.block(&[]);
    branch(&mut b, under_cap, dm_done_ok, vec![], dm_flush_cap, vec![]);

    b.at(dm_flush_cap);
    let _ = b.call(flush_metal_fn, vec![ctx], &[]);
    b.jump(dm_done_ok, vec![]);

    b.at(dm_done_ok);
    let _ = call_c(&mut b, arg_buf_m, ar_pop_m, &[bind_pool]);
    let one8_m = b.int(Bits::B8, 1);
    b.jump(cleanup_blk, vec![one8_m]);

    // === 4b. Vulkan dispatch ===
    b.at(disp_vk);
    let arg_buf_v = frame(&mut b, 64);
    let vk_dev_d = load_off(&mut b, U64, ctx, OFF_VK_DEVICE);
    let vk_queue_d = load_off(&mut b, U64, ctx, OFF_VK_QUEUE);
    let vk_cp_d = load_off(&mut b, U64, ctx, OFF_VK_CMD_POOL);
    let vk_pipe_d = load_off(&mut b, U64, pipe_entry, 16);
    let vk_pl_d = load_off(&mut b, U64, pipe_entry, 24);
    let vk_dsl_d = load_off(&mut b, U64, pipe_entry, 32);
    let total_bindings = b.binary(Binary::Add, binding_count, one64);
    let total_b32 = b.narrow(total_bindings, Bits::B32);

    // Create descriptor pool & allocate 1 descriptor set.
    let pool_sz = frame(&mut b, 8);
    {
        let _v = b.int(Bits::B32, 7);
        b.store(pool_sz, _v);
    } // STORAGE_BUFFER
    store_off(&mut b, pool_sz, 4, total_b32);
    let dpci = frame(&mut b, 40);
    zero_mem(&mut b, dpci, 40);
    {
        let _v = b.int(Bits::B32, 33);
        b.store(dpci, _v);
    }
    store_off(&mut b, dpci, 20, one32);
    store_off(&mut b, dpci, 24, one32);
    store_off(&mut b, dpci, 32, pool_sz);
    let dp_out = frame(&mut b, 8);
    let vk_create_dp = load_off(&mut b, U64, ctx, OFF_VK_CREATE_DESC_POOL);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_create_dp,
        &[vk_dev_d, dpci, zero64, dp_out],
    );
    let desc_pool = b.load(U64, dp_out);

    let dsl_ptr = frame(&mut b, 8);
    b.store(dsl_ptr, vk_dsl_d);
    let dsai = frame(&mut b, 40);
    zero_mem(&mut b, dsai, 40);
    {
        let _v = b.int(Bits::B32, 34);
        b.store(dsai, _v);
    }
    store_off(&mut b, dsai, 16, desc_pool);
    store_off(&mut b, dsai, 24, one32);
    store_off(&mut b, dsai, 32, dsl_ptr);
    let ds_out = frame(&mut b, 8);
    let vk_alloc_ds = load_off(&mut b, U64, ctx, OFF_VK_ALLOC_DESC_SETS);
    let _ = call_c(&mut b, arg_buf_v, vk_alloc_ds, &[vk_dev_d, dsai, ds_out]);
    let desc_set = b.load(U64, ds_out);

    // Update descriptor sets for all inputs + output.
    let buf_infos = frame(&mut b, 792); // 33 * 24
    let writes = frame(&mut b, 2112); // 33 * 64
    let buf_tbl = at_off(&mut b, ctx, OFF_BUF_TABLE);
    let b_stride = b.int(Bits::B64, BUF_STRIDE);
    let c64 = b.int(Bits::B64, 64);
    let whole_sz = b.int(Bits::B64, u64::MAX);

    let (w_loop, wp) = b.block(&[U64]);
    let [wi] = wp[..] else { unreachable!() };
    let (w_body, _) = b.block(&[]);
    let (w_in_h, _) = b.block(&[]);
    let (w_have_h, whp) = b.block(&[U64, U64]);
    let [h_cur, off_cur] = whp[..] else {
        unreachable!()
    };
    let (w_valid_h, _) = b.block(&[]);
    let (w_bad_h, _) = b.block(&[]);
    let (w_bad_free, _) = b.block(&[]);
    let (w_bad_done, _) = b.block(&[]);
    let (w_done, _) = b.block(&[]);
    b.jump(w_loop, vec![zero64]);

    b.at(w_loop);
    let w_more = b.compare(Compare::LessU, wi, total_bindings);
    branch(&mut b, w_more, w_body, vec![], w_done, vec![]);

    b.at(w_body);
    let is_out_b = b.compare(Compare::Equal, wi, binding_count);
    branch(
        &mut b,
        is_out_b,
        w_have_h,
        vec![out_handle, out_offset],
        w_in_h,
        vec![],
    );

    b.at(w_in_h);
    let in_h = {
        let _a = idx_addr(&mut b, in_handles, wi, c8);
        b.load(U64, _a)
    };
    let in_off = {
        let _a = idx_addr(&mut b, in_offsets, wi, c8);
        b.load(U64, _a)
    };
    b.jump(w_have_h, vec![in_h, in_off]);

    b.at(w_have_h);
    let h_valid = b.compare(Compare::LessU, zero64, h_cur);
    branch(&mut b, h_valid, w_valid_h, vec![], w_bad_h, vec![]);

    b.at(w_bad_h);
    let vk_destroy_dp_err = load_off(&mut b, U64, ctx, OFF_VK_DESTROY_DESC_POOL);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_destroy_dp_err,
        &[vk_dev_d, desc_pool, zero64],
    );
    branch(&mut b, is_out_ws, w_bad_done, vec![], w_bad_free, vec![]);

    b.at(w_bad_free);
    let _ = b.call(free_fn, vec![out_handle], &[]);
    b.jump(w_bad_done, vec![]);

    b.at(w_bad_done);
    let zero8_v = b.int(Bits::B8, 0);
    b.jump(cleanup_blk, vec![zero8_v]);

    b.at(w_valid_h);
    let slot_i = b.binary(Binary::Sub, h_cur, one64);
    let b_ent_a = idx_addr(&mut b, buf_tbl, slot_i, b_stride);
    let vk_b_handle = load_off(&mut b, U64, b_ent_a, 8);

    let bi_a = idx_addr(&mut b, buf_infos, wi, c24_2);
    b.store(bi_a, vk_b_handle);
    store_off(&mut b, bi_a, 8, off_cur);
    store_off(&mut b, bi_a, 16, whole_sz);

    let wr_a = idx_addr(&mut b, writes, wi, c64);
    zero_mem(&mut b, wr_a, 64);
    {
        let _v = b.int(Bits::B32, 35);
        b.store(wr_a, _v);
    } // VK_STRUCTURE_TYPE_WRITE_DESCRIPTOR_SET
    store_off(&mut b, wr_a, 16, desc_set);
    {
        let _v = b.narrow(wi, Bits::B32);
        store_off(&mut b, wr_a, 24, _v);
    };
    store_off(&mut b, wr_a, 32, one32);
    {
        let _v = b.int(Bits::B32, 7);
        store_off(&mut b, wr_a, 36, _v);
    }; // STORAGE_BUFFER
    store_off(&mut b, wr_a, 48, bi_a);
    {
        let _n = b.binary(Binary::Add, wi, one64);
        b.jump(w_loop, vec![_n]);
    }

    b.at(w_done);
    let vk_upd_ds = load_off(&mut b, U64, ctx, OFF_VK_UPDATE_DESC_SETS);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_upd_ds,
        &[vk_dev_d, total_bindings, writes, zero64, zero64],
    );

    // Allocate & record command buffer.
    let cbai = frame(&mut b, 32);
    zero_mem(&mut b, cbai, 32);
    {
        let _v = b.int(Bits::B32, 40);
        b.store(cbai, _v);
    }
    store_off(&mut b, cbai, 16, vk_cp_d);
    store_off(&mut b, cbai, 28, one32);
    let cb_out = frame(&mut b, 8);
    let vk_alloc_cb = load_off(&mut b, U64, ctx, OFF_VK_ALLOC_CMD_BUFS);
    let _ = call_c(&mut b, arg_buf_v, vk_alloc_cb, &[vk_dev_d, cbai, cb_out]);
    let cmd_buf = b.load(U64, cb_out);

    let cbbi = frame(&mut b, 32);
    zero_mem(&mut b, cbbi, 32);
    {
        let _v = b.int(Bits::B32, 42);
        b.store(cbbi, _v);
    }
    store_off(&mut b, cbbi, 16, one32);
    let vk_begin_cb = load_off(&mut b, U64, ctx, OFF_VK_BEGIN_CMD_BUF);
    let _ = call_c(&mut b, arg_buf_v, vk_begin_cb, &[cmd_buf, cbbi]);

    let vk_bind_pipe = load_off(&mut b, U64, ctx, OFF_VK_CMD_BIND_PIPE);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_bind_pipe,
        &[cmd_buf, one64, vk_pipe_d],
    ); // COMPUTE = 1

    let vk_bind_ds = load_off(&mut b, U64, ctx, OFF_VK_CMD_BIND_DS);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_bind_ds,
        &[
            cmd_buf, one64, vk_pl_d, zero64, one64, ds_out, zero64, zero64,
        ],
    );

    let vdx = {
        let static_dx = load_off(&mut b, U32, pipe_entry, 48);
        let has_dyn_gx = b.compare(Compare::LessU, zero32, grid_x);
        let eff_dx = b.choose(has_dyn_gx, grid_x, static_dx);
        b.widen(false, eff_dx, Bits::B64)
    };
    let vdy = {
        let _v = load_off(&mut b, U32, pipe_entry, 52);
        b.widen(false, _v, Bits::B64)
    };
    let vdz = {
        let _v = load_off(&mut b, U32, pipe_entry, 56);
        b.widen(false, _v, Bits::B64)
    };
    let vk_disp = load_off(&mut b, U64, ctx, OFF_VK_CMD_DISPATCH);
    let _ = call_c(&mut b, arg_buf_v, vk_disp, &[cmd_buf, vdx, vdy, vdz]);

    let vk_end_cb = load_off(&mut b, U64, ctx, OFF_VK_END_CMD_BUF);
    let _ = call_c(&mut b, arg_buf_v, vk_end_cb, &[cmd_buf]);

    let sub = frame(&mut b, 72);
    zero_mem(&mut b, sub, 72);
    {
        let _v = b.int(Bits::B32, 4);
        b.store(sub, _v);
    }
    store_off(&mut b, sub, 40, one32);
    store_off(&mut b, sub, 48, cb_out);
    let vk_submit = load_off(&mut b, U64, ctx, OFF_VK_QUEUE_SUBMIT);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_submit,
        &[vk_queue_d, one64, sub, zero64],
    );
    let vk_wait = load_off(&mut b, U64, ctx, OFF_VK_QUEUE_WAIT_IDLE);
    let _ = call_c(&mut b, arg_buf_v, vk_wait, &[vk_queue_d]);

    let vk_free_cb = load_off(&mut b, U64, ctx, OFF_VK_FREE_CMD_BUFS);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_free_cb,
        &[vk_dev_d, vk_cp_d, one64, cb_out],
    );
    let vk_destroy_dp = load_off(&mut b, U64, ctx, OFF_VK_DESTROY_DESC_POOL);
    let _ = call_c(
        &mut b,
        arg_buf_v,
        vk_destroy_dp,
        &[vk_dev_d, desc_pool, zero64],
    );
    let one8_v = b.int(Bits::B8, 1);
    b.jump(cleanup_blk, vec![one8_v]);

    // 5. Free temporary inline input buffers.
    b.at(cleanup_blk);
    let (cl_loop, clp) = b.block(&[U64]);
    let [ci] = clp[..] else { unreachable!() };
    let (cl_body, _) = b.block(&[]);
    let (cl_free, _) = b.block(&[]);
    let (cl_next, _) = b.block(&[]);
    let (cl_done, _) = b.block(&[]);
    b.jump(cl_loop, vec![zero64]);

    b.at(cl_loop);
    let c_more = b.compare(Compare::LessU, ci, binding_count);
    branch(&mut b, c_more, cl_body, vec![], cl_done, vec![]);

    b.at(cl_body);
    let is_t = {
        let _a = idx_addr(&mut b, in_is_temp, ci, c8);
        b.load(U64, _a)
    };
    let need_f = b.compare(Compare::LessU, zero64, is_t);
    branch(&mut b, need_f, cl_free, vec![], cl_next, vec![]);

    b.at(cl_free);
    let fh = {
        let _a = idx_addr(&mut b, in_handles, ci, c8);
        b.load(U64, _a)
    };
    let _ = b.call(free_fn, vec![fh], &[]);
    b.jump(cl_next, vec![]);

    b.at(cl_next);
    {
        let _n = b.binary(Binary::Add, ci, one64);
        b.jump(cl_loop, vec![_n]);
    }

    // 6. Return resident handle or download inline output (or fail cleanly if cl_ok == 0).
    b.at(cl_done);
    let (cl_ret_ok, _) = b.block(&[]);
    branch(&mut b, cl_ok, cl_ret_ok, vec![], cpu_blk, vec![]);

    b.at(cl_ret_ok);
    let out_res_c = b.int(Bits::B32, u64::from(OUT_RESIDENT));
    let is_out_res0 = b.compare(Compare::Equal, out_mode, out_res_c);
    let is_out_res = b.binary(Binary::Or, is_out_res0, is_out_ws);
    let (ret_res, _) = b.block(&[]);
    let (ret_inl, _) = b.block(&[]);
    branch(&mut b, is_out_res, ret_res, vec![], ret_inl, vec![]);

    b.at(ret_res);
    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8, out_handle]);

    b.at(ret_inl);
    let one8_2 = b.int(Bits::B8, 1);
    let _ = b.call(
        download_fn,
        vec![out_handle, out_ptr, out_bytes, one8_2],
        &[U8],
    );
    b.ret(vec![one8_2, zero64]);

    b.at(cpu_blk);
    let zero8 = b.int(Bits::B8, 0);
    b.ret(vec![zero8, zero64]);

    b.finish(&[U8, U64])
}

/// Directly blits a GPU-resident `[h, w, 3]f32` Metal buffer into a cached
/// cross-process `IOSurface`-backed `MTLTexture` on the GPU with zero CPU
/// pixel readback and zero CPU `f32 -> rgba8` conversion.
///
/// Signature: `(tex_id: u64, buf_handle: u64, width: u32, height: u32, byte_len: u64) -> u64`.
/// Returns `((SHARED_SURFACE_IOSURFACE as u64) << 32) | (iosurface_id as u64)`
/// on success, or `0` when running on a non-Metal backend or when fallback is needed.
pub(super) fn blit_shared_surface(
    init_fn: usize,
    flush_metal_fn: usize,
    fail_metal_fn: usize,
) -> Function {
    let mut b = Builder::new();
    let [tex_id, buf_handle, width, height, byte_len] = b.params(&[U64, U64, U32, U32, U64])[..]
    else {
        unreachable!()
    };

    let zero64 = b.int(Bits::B64, 0);
    let one64 = b.int(Bits::B64, 1);
    let two64 = b.int(Bits::B64, 2);
    let zero32 = b.int(Bits::B32, 0);

    let (fail_ret, _) = b.block(&[]);
    let (check_dims, _) = b.block(&[]);
    let (call_init, _) = b.block(&[]);
    let (check_metal, _) = b.block(&[]);
    let (check_blit_init, _) = b.block(&[]);
    let (do_blit_init, _) = b.block(&[]);
    let (mark_init_fail, _) = b.block(&[]);
    let (cache_search, _) = b.block(&[]);

    // 1. Validate inputs: non-zero handle, non-zero dims, non-zero byte_len.
    let no_buf = b.compare(Compare::Equal, buf_handle, zero64);
    branch(&mut b, no_buf, fail_ret, vec![], check_dims, vec![]);

    b.at(check_dims);
    let w_pos = b.compare(Compare::LessU, zero32, width);
    let h_pos = b.compare(Compare::LessU, zero32, height);
    let b_pos = b.compare(Compare::LessU, zero64, byte_len);
    let wh_ok = b.binary(Binary::And, w_pos, h_pos);
    let all_ok = b.binary(Binary::And, wh_ok, b_pos);
    branch(&mut b, all_ok, call_init, vec![], fail_ret, vec![]);

    b.at(call_init);
    let ctx = b.call(init_fn, vec![], &[ADDR])[0];
    let ctx_scratch = frame(&mut b, 8);
    let ctx_u64 = addr_to_u64(&mut b, ctx_scratch, ctx);
    let no_ctx = b.compare(Compare::Equal, ctx_u64, zero64);
    branch(&mut b, no_ctx, fail_ret, vec![], check_metal, vec![]);

    b.at(check_metal);
    let status = b.load(U64, ctx);
    let is_mtl = b.compare(Compare::Equal, status, one64);
    branch(&mut b, is_mtl, check_blit_init, vec![], fail_ret, vec![]);

    // 2. Lazy-init IOSurface + CoreFoundation + Metal blit PSO once per process.
    b.at(check_blit_init);
    let init_state = load_off(&mut b, U64, ctx, OFF_MTL_BLIT_INIT);
    let is_ready = b.compare(Compare::Equal, init_state, one64);
    let (check_uninit, _) = b.block(&[]);
    branch(&mut b, is_ready, cache_search, vec![], check_uninit, vec![]);

    b.at(check_uninit);
    let is_uninit = b.compare(Compare::Equal, init_state, zero64);
    branch(&mut b, is_uninit, do_blit_init, vec![], fail_ret, vec![]);

    b.at(do_blit_init);
    let arg_buf = frame(&mut b, 64);
    let str_buf = frame(&mut b, 128);
    let ptr_scratch = frame(&mut b, 8);

    store_bytes(
        &mut b,
        str_buf,
        b"/System/Library/Frameworks/IOSurface.framework/IOSurface\0",
    );
    let iosurf_lib = raw(&mut b, Raw::GpuDlOpen, vec![str_buf]);
    let no_ios = b.compare(Compare::Equal, iosurf_lib, zero64);
    let (bi_cf, _) = b.block(&[]);
    branch(&mut b, no_ios, mark_init_fail, vec![], bi_cf, vec![]);

    b.at(bi_cf);
    store_bytes(
        &mut b,
        str_buf,
        b"/System/Library/Frameworks/CoreFoundation.framework/CoreFoundation\0",
    );
    let cf_lib = raw(&mut b, Raw::GpuDlOpen, vec![str_buf]);
    let no_cf = b.compare(Compare::Equal, cf_lib, zero64);
    let (bi_syms, _) = b.block(&[]);
    branch(&mut b, no_cf, mark_init_fail, vec![], bi_syms, vec![]);

    b.at(bi_syms);
    let fn_ios_create = dlsym_str(&mut b, iosurf_lib, str_buf, b"IOSurfaceCreate\0");
    let fn_ios_get_id = dlsym_str(&mut b, iosurf_lib, str_buf, b"IOSurfaceGetID\0");
    let sym_k_w = dlsym_str(&mut b, iosurf_lib, str_buf, b"kIOSurfaceWidth\0");
    let sym_k_h = dlsym_str(&mut b, iosurf_lib, str_buf, b"kIOSurfaceHeight\0");
    let sym_k_bpe = dlsym_str(&mut b, iosurf_lib, str_buf, b"kIOSurfaceBytesPerElement\0");
    let sym_k_bpr = dlsym_str(&mut b, iosurf_lib, str_buf, b"kIOSurfaceBytesPerRow\0");
    let sym_k_alloc = dlsym_str(&mut b, iosurf_lib, str_buf, b"kIOSurfaceAllocSize\0");
    let sym_k_glob = dlsym_str(&mut b, iosurf_lib, str_buf, b"kIOSurfaceIsGlobal\0");

    let fn_cf_dict = dlsym_str(&mut b, cf_lib, str_buf, b"CFDictionaryCreate\0");
    let fn_cf_num = dlsym_str(&mut b, cf_lib, str_buf, b"CFNumberCreate\0");
    let fn_cf_rel = dlsym_str(&mut b, cf_lib, str_buf, b"CFRelease\0");
    let sym_cf_true = dlsym_str(&mut b, cf_lib, str_buf, b"kCFBooleanTrue\0");
    let sym_key_cbs = dlsym_str(&mut b, cf_lib, str_buf, b"kCFTypeDictionaryKeyCallBacks\0");
    let sym_val_cbs = dlsym_str(
        &mut b,
        cf_lib,
        str_buf,
        b"kCFTypeDictionaryValueCallBacks\0",
    );

    // Verify all required symbols resolved non-zero.
    let mut syms_ok = b.int(Bits::B8, 1);
    for s in [
        fn_ios_create,
        fn_ios_get_id,
        sym_k_w,
        sym_k_h,
        sym_k_bpe,
        sym_k_bpr,
        sym_k_alloc,
        sym_k_glob,
        fn_cf_dict,
        fn_cf_num,
        fn_cf_rel,
        sym_cf_true,
        sym_key_cbs,
        sym_val_cbs,
    ] {
        let nz = b.compare(Compare::LessU, zero64, s);
        syms_ok = b.binary(Binary::And, syms_ok, nz);
    }
    let (bi_deref, _) = b.block(&[]);
    branch(&mut b, syms_ok, bi_deref, vec![], mark_init_fail, vec![]);

    b.at(bi_deref);
    store_off(&mut b, ctx, OFF_IOSURF_CREATE, fn_ios_create);
    store_off(&mut b, ctx, OFF_IOSURF_GET_ID, fn_ios_get_id);
    store_off(&mut b, ctx, OFF_CF_DICT_CREATE, fn_cf_dict);
    store_off(&mut b, ctx, OFF_CF_NUM_CREATE, fn_cf_num);
    store_off(&mut b, ctx, OFF_CF_RELEASE, fn_cf_rel);
    store_off(&mut b, ctx, OFF_CF_KEY_CBS, sym_key_cbs);
    store_off(&mut b, ctx, OFF_CF_VAL_CBS, sym_val_cbs);

    // Dereference CFStringRef* / CFBooleanRef* global symbol pointers.
    for (off, sym) in [
        (OFF_IOSURF_K_WIDTH, sym_k_w),
        (OFF_IOSURF_K_HEIGHT, sym_k_h),
        (OFF_IOSURF_K_BPE, sym_k_bpe),
        (OFF_IOSURF_K_BPR, sym_k_bpr),
        (OFF_IOSURF_K_ALLOC, sym_k_alloc),
        (OFF_IOSURF_K_GLOBAL, sym_k_glob),
        (OFF_CF_BOOL_TRUE, sym_cf_true),
    ] {
        let addr = u64_to_addr(&mut b, ptr_scratch, sym);
        let val = b.load(U64, addr);
        store_off(&mut b, ctx, off, val);
    }

    // Register Metal texture class & selectors.
    let objc_get_class = load_off(&mut b, U64, ctx, OFF_OBJC_GET_CLASS);
    let sel_reg = load_off(&mut b, U64, ctx, OFF_SEL_REGISTER);
    store_bytes(&mut b, str_buf, b"MTLTextureDescriptor\0");
    let cls_tex_desc = call_c(&mut b, arg_buf, objc_get_class, &[str_buf]);
    let no_cls = b.compare(Compare::Equal, cls_tex_desc, zero64);
    let (bi_sels, _) = b.block(&[]);
    branch(&mut b, no_cls, mark_init_fail, vec![], bi_sels, vec![]);

    b.at(bi_sels);
    store_off(&mut b, ctx, OFF_CLS_MTL_TEX_DESC, cls_tex_desc);
    let tex_sels: &[(u64, &[u8])] = &[
        (
            OFF_SEL_TEX2D_DESC,
            b"texture2DDescriptorWithPixelFormat:width:height:mipmapped:\0",
        ),
        (OFF_SEL_SET_USAGE, b"setUsage:\0"),
        (OFF_SEL_SET_STORAGE, b"setStorageMode:\0"),
        (
            OFF_SEL_NEW_TEX_IOSURF,
            b"newTextureWithDescriptor:iosurface:plane:\0",
        ),
        (OFF_SEL_SET_TEX, b"setTexture:atIndex:\0"),
    ];
    for &(off, name) in tex_sels {
        let sel = reg_sel(&mut b, arg_buf, sel_reg, str_buf, name);
        store_off(&mut b, ctx, off, sel);
    }

    // Compile the built-in BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE compute pipeline once.
    let device_i = load_off(&mut b, U64, ctx, OFF_MTL_DEVICE);
    let msg_send_i = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let ar_push_i = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_PUSH);
    let ar_pop_i = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_POP);
    let ns_cls_i = load_off(&mut b, U64, ctx, OFF_CLS_NSSTRING);
    let sel_alloc_i = load_off(&mut b, U64, ctx, OFF_SEL_ALLOC);
    let sel_init_b_i = load_off(&mut b, U64, ctx, OFF_SEL_INIT_BYTES);
    let sel_new_lib_i = load_off(&mut b, U64, ctx, OFF_SEL_NEW_LIB);
    let sel_new_fn_i = load_off(&mut b, U64, ctx, OFF_SEL_NEW_FN);
    let sel_new_pso_i = load_off(&mut b, U64, ctx, OFF_SEL_NEW_PSO);
    let sel_rel_i = load_off(&mut b, U64, ctx, OFF_SEL_RELEASE);

    let pool_i = call_c(&mut b, arg_buf, ar_push_i, &[]);
    let msl_bytes = BLIT_RGB_F32_TO_RGBA8_MSL_SOURCE.as_bytes();
    let msl_frame_len = ((msl_bytes.len() as u64) + 15) & !15;
    let msl_buf = frame(&mut b, msl_frame_len);
    store_bytes(&mut b, msl_buf, msl_bytes);
    let msl_len = b.int(Bits::B64, msl_bytes.len() as u64);
    let utf8 = b.int(Bits::B64, 4);
    let err_slot = frame(&mut b, 8);
    b.store(err_slot, zero64);

    let src_alloc = call_c(&mut b, arg_buf, msg_send_i, &[ns_cls_i, sel_alloc_i]);
    let src_ns = call_c(
        &mut b,
        arg_buf,
        msg_send_i,
        &[src_alloc, sel_init_b_i, msl_buf, msl_len, utf8],
    );
    let lib = call_c(
        &mut b,
        arg_buf,
        msg_send_i,
        &[device_i, sel_new_lib_i, src_ns, zero64, err_slot],
    );
    let _ = call_c(&mut b, arg_buf, msg_send_i, &[src_ns, sel_rel_i]);
    let no_lib = b.compare(Compare::Equal, lib, zero64);
    let (bi_pop_fail, _) = b.block(&[]);
    let (bi_fn, _) = b.block(&[]);
    branch(&mut b, no_lib, bi_pop_fail, vec![], bi_fn, vec![]);

    b.at(bi_fn);
    const ENTRY_NAME: &[u8] = b"smith_blit_rgb_f32_to_rgba8";
    store_bytes(&mut b, str_buf, ENTRY_NAME);
    let ent_len = b.int(Bits::B64, ENTRY_NAME.len() as u64);
    let ent_alloc = call_c(&mut b, arg_buf, msg_send_i, &[ns_cls_i, sel_alloc_i]);
    let ent_ns = call_c(
        &mut b,
        arg_buf,
        msg_send_i,
        &[ent_alloc, sel_init_b_i, str_buf, ent_len, utf8],
    );
    let fn_obj = call_c(&mut b, arg_buf, msg_send_i, &[lib, sel_new_fn_i, ent_ns]);
    let _ = call_c(&mut b, arg_buf, msg_send_i, &[ent_ns, sel_rel_i]);
    let _ = call_c(&mut b, arg_buf, msg_send_i, &[lib, sel_rel_i]);
    let no_fn = b.compare(Compare::Equal, fn_obj, zero64);
    let (bi_pso, _) = b.block(&[]);
    branch(&mut b, no_fn, bi_pop_fail, vec![], bi_pso, vec![]);

    b.at(bi_pso);
    b.store(err_slot, zero64);
    let pso = call_c(
        &mut b,
        arg_buf,
        msg_send_i,
        &[device_i, sel_new_pso_i, fn_obj, err_slot],
    );
    let _ = call_c(&mut b, arg_buf, msg_send_i, &[fn_obj, sel_rel_i]);
    let no_pso = b.compare(Compare::Equal, pso, zero64);
    let (bi_ok, _) = b.block(&[]);
    branch(&mut b, no_pso, bi_pop_fail, vec![], bi_ok, vec![]);

    b.at(bi_ok);
    let _ = call_c(&mut b, arg_buf, ar_pop_i, &[pool_i]);
    store_off(&mut b, ctx, OFF_MTL_BLIT_PSO, pso);
    store_off(&mut b, ctx, OFF_MTL_BLIT_INIT, one64);
    b.jump(cache_search, vec![]);

    b.at(bi_pop_fail);
    let _ = call_c(&mut b, arg_buf, ar_pop_i, &[pool_i]);
    b.jump(mark_init_fail, vec![]);

    b.at(mark_init_fail);
    store_off(&mut b, ctx, OFF_MTL_BLIT_INIT, two64);
    b.jump(fail_ret, vec![]);

    // 3. Look up (tex_id, width, height) in the 32-entry double-buffered IOSurface cache.
    b.at(cache_search);
    let cache_base = at_off(&mut b, ctx, OFF_MTL_TEX_CACHE);
    let cap = b.int(Bits::B64, MTL_TEX_CACHE_CAP);
    let stride = b.int(Bits::B64, MTL_TEX_CACHE_STRIDE);

    let (cs_loop, cs_p) = b.block(&[U64, U64]);
    let [ci, empty_slot] = cs_p[..] else {
        unreachable!()
    };
    let (cs_body, _) = b.block(&[]);
    let (cs_match_id, _) = b.block(&[]);
    let (cs_check_empty, _) = b.block(&[]);
    let (cs_not_found, _) = b.block(&[]);
    let (cs_reset_entry, reset_p) = b.block(&[U64]);
    let [target_slot] = reset_p[..] else {
        unreachable!()
    };
    let (alloc_sub_slot, alloc_sub_p) = b.block(&[ADDR, ADDR, U64]);
    let [entry_addr, sub_slot, is_slot0] = alloc_sub_p[..] else {
        unreachable!()
    };
    let (do_dispatch, disp_p) = b.block(&[U64, U32]);
    let [mtl_tex, surf_id] = disp_p[..] else {
        unreachable!()
    };

    b.jump(cs_loop, vec![zero64, cap]);

    b.at(cs_loop);
    let more = b.compare(Compare::LessU, ci, cap);
    branch(&mut b, more, cs_body, vec![], cs_not_found, vec![]);

    b.at(cs_body);
    let ent = idx_addr(&mut b, cache_base, ci, stride);
    let ent_id = b.load(U64, ent);
    let id_eq = b.compare(Compare::Equal, ent_id, tex_id);
    branch(&mut b, id_eq, cs_match_id, vec![], cs_check_empty, vec![]);

    b.at(cs_match_id);
    let ent_w = load_off(&mut b, U32, ent, 8);
    let ent_h = load_off(&mut b, U32, ent, 12);
    let w_eq = b.compare(Compare::Equal, ent_w, width);
    let h_eq = b.compare(Compare::Equal, ent_h, height);
    let dims_eq = b.binary(Binary::And, w_eq, h_eq);
    let (cs_hit, _) = b.block(&[]);
    branch(&mut b, dims_eq, cs_hit, vec![], cs_reset_entry, vec![ci]);

    b.at(cs_hit);
    // Ping-pong between slot 0 and slot 1 so the GPU compute process writes
    // surface B while the window process samples surface A.
    let cur_sub = load_off(&mut b, U64, ent, 16);
    let next_sub = b.binary(Binary::Xor, cur_sub, one64);
    store_off(&mut b, ent, 16, next_sub);
    let sub_base = at_off(&mut b, ent, MTL_TEX_SUBSLOT_BASE);
    let sub_stride = b.int(Bits::B64, MTL_TEX_SUBSLOT_STRIDE);
    let hit_sub = idx_addr(&mut b, sub_base, cur_sub, sub_stride);
    let hit_tex = load_off(&mut b, U64, hit_sub, 8);
    let hit_sid = load_off(&mut b, U32, hit_sub, 16);
    let has_sub_tex = b.compare(Compare::LessU, zero64, hit_tex);
    branch(
        &mut b,
        has_sub_tex,
        do_dispatch,
        vec![hit_tex, hit_sid],
        alloc_sub_slot,
        vec![ent, hit_sub, zero64],
    );

    b.at(cs_check_empty);
    let is_empty = b.compare(Compare::Equal, ent_id, zero64);
    let no_empty_yet = b.compare(Compare::Equal, empty_slot, cap);
    let record_empty = b.binary(Binary::And, is_empty, no_empty_yet);
    let next_empty = b.choose(record_empty, ci, empty_slot);
    let next_ci = b.binary(Binary::Add, ci, one64);
    b.jump(cs_loop, vec![next_ci, next_empty]);

    b.at(cs_not_found);
    let has_empty = b.compare(Compare::LessU, empty_slot, cap);
    let (cs_evict_rr, _) = b.block(&[]);
    branch(
        &mut b,
        has_empty,
        cs_reset_entry,
        vec![empty_slot],
        cs_evict_rr,
        vec![],
    );

    b.at(cs_evict_rr);
    let rr = load_off(&mut b, U64, ctx, OFF_MTL_TEX_CACHE_NEXT);
    let rr_next = b.binary(Binary::Add, rr, one64);
    let rr_wrap = b.compare(Compare::LessU, rr_next, cap);
    let rr_saved = b.choose(rr_wrap, rr_next, zero64);
    store_off(&mut b, ctx, OFF_MTL_TEX_CACHE_NEXT, rr_saved);
    b.jump(cs_reset_entry, vec![rr]);

    // 4a. Reset `target_slot` (flushing any in-flight unretained command buffer
    // before releasing both ping-pong sub-slots), then allocate sub-slot 0.
    b.at(cs_reset_entry);
    let arg_buf_r = frame(&mut b, 64);
    let msg_send_r = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let sel_rel_r = load_off(&mut b, U64, ctx, OFF_SEL_RELEASE);
    let cf_rel_r = load_off(&mut b, U64, ctx, OFF_CF_RELEASE);
    let slot_addr = idx_addr(&mut b, cache_base, target_slot, stride);
    let old_surf0 = load_off(&mut b, U64, slot_addr, MTL_TEX_SUBSLOT_BASE);
    let old_tex0 = load_off(&mut b, U64, slot_addr, MTL_TEX_SUBSLOT_BASE + 8);
    let old_surf1 = load_off(
        &mut b,
        U64,
        slot_addr,
        MTL_TEX_SUBSLOT_BASE + MTL_TEX_SUBSLOT_STRIDE,
    );
    let old_tex1 = load_off(
        &mut b,
        U64,
        slot_addr,
        MTL_TEX_SUBSLOT_BASE + MTL_TEX_SUBSLOT_STRIDE + 8,
    );
    let any_old_0 = b.binary(Binary::Or, old_surf0, old_tex0);
    let any_old_1 = b.binary(Binary::Or, old_surf1, old_tex1);
    let any_old = b.binary(Binary::Or, any_old_0, any_old_1);
    let has_any_old = b.compare(Compare::LessU, zero64, any_old);
    let (flush_before_rel, _) = b.block(&[]);
    let (init_fresh_entry, _) = b.block(&[]);
    branch(
        &mut b,
        has_any_old,
        flush_before_rel,
        vec![],
        init_fresh_entry,
        vec![],
    );

    b.at(flush_before_rel);
    // Ensure no unretained Metal command buffer still references evicted textures.
    let _ = b.call(flush_metal_fn, vec![ctx], &[]);
    for (obj, is_cf) in [
        (old_tex0, false),
        (old_surf0, true),
        (old_tex1, false),
        (old_surf1, true),
    ] {
        let non_null = b.compare(Compare::LessU, zero64, obj);
        let (rel_b, _) = b.block(&[]);
        let (nxt_b, _) = b.block(&[]);
        branch(&mut b, non_null, rel_b, vec![], nxt_b, vec![]);
        b.at(rel_b);
        if is_cf {
            let _ = call_c(&mut b, arg_buf_r, cf_rel_r, &[obj]);
        } else {
            let _ = call_c(&mut b, arg_buf_r, msg_send_r, &[obj, sel_rel_r]);
        }
        b.jump(nxt_b, vec![]);
        b.at(nxt_b);
    }
    b.jump(init_fresh_entry, vec![]);

    b.at(init_fresh_entry);
    store_off(&mut b, slot_addr, 0, tex_id);
    store_off(&mut b, slot_addr, 8, width);
    store_off(&mut b, slot_addr, 12, height);
    store_off(&mut b, slot_addr, 16, one64); // Next call will use slot 1
    store_off(&mut b, slot_addr, MTL_TEX_SUBSLOT_BASE, zero64);
    store_off(&mut b, slot_addr, MTL_TEX_SUBSLOT_BASE + 8, zero64);
    store_off(&mut b, slot_addr, MTL_TEX_SUBSLOT_BASE + 16, zero32);
    store_off(
        &mut b,
        slot_addr,
        MTL_TEX_SUBSLOT_BASE + MTL_TEX_SUBSLOT_STRIDE,
        zero64,
    );
    store_off(
        &mut b,
        slot_addr,
        MTL_TEX_SUBSLOT_BASE + MTL_TEX_SUBSLOT_STRIDE + 8,
        zero64,
    );
    store_off(
        &mut b,
        slot_addr,
        MTL_TEX_SUBSLOT_BASE + MTL_TEX_SUBSLOT_STRIDE + 16,
        zero32,
    );
    let sub0 = at_off(&mut b, slot_addr, MTL_TEX_SUBSLOT_BASE);
    b.jump(alloc_sub_slot, vec![slot_addr, sub0, one64]);

    // 4b. Allocate a new IOSurface + MTLTexture in `sub_slot`.
    b.at(alloc_sub_slot);
    let arg_buf_a = frame(&mut b, 64);
    let msg_send_a = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let cf_rel_a = load_off(&mut b, U64, ctx, OFF_CF_RELEASE);

    let (alloc_sub_fail, _) = b.block(&[]);

    let w64 = b.widen(false, width, Bits::B64);
    let h64 = b.widen(false, height, Bits::B64);
    let four64 = b.int(Bits::B64, 4);
    let fifteen64 = b.int(Bits::B64, 15);
    let mask16 = b.int(Bits::B64, !15u64);
    let raw_bpr = b.binary(Binary::Mul, w64, four64);
    let bpr_plus = b.binary(Binary::Add, raw_bpr, fifteen64);
    let bpr64 = b.binary(Binary::And, bpr_plus, mask16);
    let alloc64 = b.binary(Binary::Mul, bpr64, h64);

    let nums_buf = frame(&mut b, 32);
    let bpe32 = b.int(Bits::B32, 4);
    let bpr32 = b.narrow(bpr64, Bits::B32);
    let alloc32 = b.narrow(alloc64, Bits::B32);
    b.store(nums_buf, width);
    let n4 = at_off(&mut b, nums_buf, 4);
    b.store(n4, height);
    let n8 = at_off(&mut b, nums_buf, 8);
    b.store(n8, bpe32);
    let n12 = at_off(&mut b, nums_buf, 12);
    b.store(n12, bpr32);
    let n16 = at_off(&mut b, nums_buf, 16);
    b.store(n16, alloc32);

    let fn_cf_num_a = load_off(&mut b, U64, ctx, OFF_CF_NUM_CREATE);
    let fn_cf_dict_a = load_off(&mut b, U64, ctx, OFF_CF_DICT_CREATE);
    let fn_ios_create_a = load_off(&mut b, U64, ctx, OFF_IOSURF_CREATE);
    let fn_ios_get_id_a = load_off(&mut b, U64, ctx, OFF_IOSURF_GET_ID);
    let sint32_ty = b.int(Bits::B64, 3); // kCFNumberSInt32Type

    let cf_nw = call_c(
        &mut b,
        arg_buf_a,
        fn_cf_num_a,
        &[zero64, sint32_ty, nums_buf],
    );
    let cf_nh = call_c(&mut b, arg_buf_a, fn_cf_num_a, &[zero64, sint32_ty, n4]);
    let cf_nbpe = call_c(&mut b, arg_buf_a, fn_cf_num_a, &[zero64, sint32_ty, n8]);
    let cf_nbpr = call_c(&mut b, arg_buf_a, fn_cf_num_a, &[zero64, sint32_ty, n12]);
    let cf_nalloc = call_c(&mut b, arg_buf_a, fn_cf_num_a, &[zero64, sint32_ty, n16]);

    let keys_buf = frame(&mut b, 48);
    let vals_buf = frame(&mut b, 48);
    let kw = load_off(&mut b, U64, ctx, OFF_IOSURF_K_WIDTH);
    let kh = load_off(&mut b, U64, ctx, OFF_IOSURF_K_HEIGHT);
    let kbpe = load_off(&mut b, U64, ctx, OFF_IOSURF_K_BPE);
    let kbpr = load_off(&mut b, U64, ctx, OFF_IOSURF_K_BPR);
    let kalloc = load_off(&mut b, U64, ctx, OFF_IOSURF_K_ALLOC);
    let kglob = load_off(&mut b, U64, ctx, OFF_IOSURF_K_GLOBAL);
    let cf_true = load_off(&mut b, U64, ctx, OFF_CF_BOOL_TRUE);
    let key_cbs = load_off(&mut b, U64, ctx, OFF_CF_KEY_CBS);
    let val_cbs = load_off(&mut b, U64, ctx, OFF_CF_VAL_CBS);

    store_off(&mut b, keys_buf, 0, kw);
    store_off(&mut b, keys_buf, 8, kh);
    store_off(&mut b, keys_buf, 16, kbpe);
    store_off(&mut b, keys_buf, 24, kbpr);
    store_off(&mut b, keys_buf, 32, kalloc);
    store_off(&mut b, keys_buf, 40, kglob);

    store_off(&mut b, vals_buf, 0, cf_nw);
    store_off(&mut b, vals_buf, 8, cf_nh);
    store_off(&mut b, vals_buf, 16, cf_nbpe);
    store_off(&mut b, vals_buf, 24, cf_nbpr);
    store_off(&mut b, vals_buf, 32, cf_nalloc);
    store_off(&mut b, vals_buf, 40, cf_true);

    let six64 = b.int(Bits::B64, 6);
    let dict = call_c(
        &mut b,
        arg_buf_a,
        fn_cf_dict_a,
        &[zero64, keys_buf, vals_buf, six64, key_cbs, val_cbs],
    );
    let has_dict = b.compare(Compare::LessU, zero64, dict);
    let (do_ios_create, _) = b.block(&[]);
    let (after_ios_create, surf_p) = b.block(&[U64]);
    let [new_surf] = surf_p[..] else {
        unreachable!()
    };
    branch(
        &mut b,
        has_dict,
        do_ios_create,
        vec![],
        after_ios_create,
        vec![zero64],
    );

    b.at(do_ios_create);
    let created_surf = call_c(&mut b, arg_buf_a, fn_ios_create_a, &[dict]);
    b.jump(after_ios_create, vec![created_surf]);

    b.at(after_ios_create);
    // Release temporary CFDictionary & CFNumbers safely (guarding against NULL on OOM).
    for cf_obj in [dict, cf_nw, cf_nh, cf_nbpe, cf_nbpr, cf_nalloc] {
        let non_null = b.compare(Compare::LessU, zero64, cf_obj);
        let (rel_blk, _) = b.block(&[]);
        let (next_blk, _) = b.block(&[]);
        branch(&mut b, non_null, rel_blk, vec![], next_blk, vec![]);
        b.at(rel_blk);
        let _ = call_c(&mut b, arg_buf_a, cf_rel_a, &[cf_obj]);
        b.jump(next_blk, vec![]);
        b.at(next_blk);
    }

    let no_surf = b.compare(Compare::Equal, new_surf, zero64);
    let (create_mtl_tex, _) = b.block(&[]);
    branch(
        &mut b,
        no_surf,
        alloc_sub_fail,
        vec![],
        create_mtl_tex,
        vec![],
    );

    b.at(create_mtl_tex);
    let new_sid64 = call_c(&mut b, arg_buf_a, fn_ios_get_id_a, &[new_surf]);
    let new_sid32 = b.narrow(new_sid64, Bits::B32);
    let zero_sid = b.compare(Compare::Equal, new_sid32, zero32);
    let (zero_sid_fail, _) = b.block(&[]);
    let (have_sid_blk, _) = b.block(&[]);
    branch(
        &mut b,
        zero_sid,
        zero_sid_fail,
        vec![],
        have_sid_blk,
        vec![],
    );

    b.at(zero_sid_fail);
    let _ = call_c(&mut b, arg_buf_a, cf_rel_a, &[new_surf]);
    b.jump(alloc_sub_fail, vec![]);

    b.at(have_sid_blk);
    let ar_push_a = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_PUSH);
    let ar_pop_a = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_POP);
    let pool_a = call_c(&mut b, arg_buf_a, ar_push_a, &[]);

    let cls_td = load_off(&mut b, U64, ctx, OFF_CLS_MTL_TEX_DESC);
    let sel_td = load_off(&mut b, U64, ctx, OFF_SEL_TEX2D_DESC);
    let sel_usage = load_off(&mut b, U64, ctx, OFF_SEL_SET_USAGE);
    let sel_storage = load_off(&mut b, U64, ctx, OFF_SEL_SET_STORAGE);
    let sel_new_tex = load_off(&mut b, U64, ctx, OFF_SEL_NEW_TEX_IOSURF);
    let device_a = load_off(&mut b, U64, ctx, OFF_MTL_DEVICE);

    let pix_fmt = b.int(Bits::B64, 70); // MTLPixelFormatRGBA8Unorm
    let tex_desc = call_c(
        &mut b,
        arg_buf_a,
        msg_send_a,
        &[cls_td, sel_td, pix_fmt, w64, h64, zero64],
    );
    let no_desc = b.compare(Compare::Equal, tex_desc, zero64);
    let (alloc_tex_fail, _) = b.block(&[]);
    let (bind_ios_tex, _) = b.block(&[]);
    branch(
        &mut b,
        no_desc,
        alloc_tex_fail,
        vec![],
        bind_ios_tex,
        vec![],
    );

    b.at(bind_ios_tex);
    let usage_rw = b.int(Bits::B64, 3); // ShaderRead | ShaderWrite
    let _ = call_c(
        &mut b,
        arg_buf_a,
        msg_send_a,
        &[tex_desc, sel_usage, usage_rw],
    );
    let _ = call_c(
        &mut b,
        arg_buf_a,
        msg_send_a,
        &[tex_desc, sel_storage, zero64],
    );
    let new_tex = call_c(
        &mut b,
        arg_buf_a,
        msg_send_a,
        &[device_a, sel_new_tex, tex_desc, new_surf, zero64],
    );
    let no_new_tex = b.compare(Compare::Equal, new_tex, zero64);
    let (save_cache_blk, _) = b.block(&[]);
    branch(
        &mut b,
        no_new_tex,
        alloc_tex_fail,
        vec![],
        save_cache_blk,
        vec![],
    );

    b.at(alloc_tex_fail);
    let _ = call_c(&mut b, arg_buf_a, ar_pop_a, &[pool_a]);
    let _ = call_c(&mut b, arg_buf_a, cf_rel_a, &[new_surf]);
    b.jump(alloc_sub_fail, vec![]);

    b.at(alloc_sub_fail);
    let clear_entry = b.compare(Compare::LessU, zero64, is_slot0);
    let (clear_entry_blk, _) = b.block(&[]);
    branch(
        &mut b,
        clear_entry,
        clear_entry_blk,
        vec![],
        fail_ret,
        vec![],
    );

    b.at(clear_entry_blk);
    store_off(&mut b, entry_addr, 0, zero64);
    b.jump(fail_ret, vec![]);

    b.at(save_cache_blk);
    let _ = call_c(&mut b, arg_buf_a, ar_pop_a, &[pool_a]);
    store_off(&mut b, sub_slot, 0, new_surf);
    store_off(&mut b, sub_slot, 8, new_tex);
    store_off(&mut b, sub_slot, 16, new_sid32);
    b.jump(do_dispatch, vec![new_tex, new_sid32]);

    // 5. Encode the GPU compute blit into the active Metal compute batch and flush.
    b.at(do_dispatch);
    let arg_buf_d = frame(&mut b, 64);
    let msg_send_d = load_off(&mut b, U64, ctx, OFF_OBJC_MSG_SEND);
    let ar_push_d = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_PUSH);
    let ar_pop_d = load_off(&mut b, U64, ctx, OFF_AUTORELEASE_POP);

    let cur_cmd = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_CMD);
    let no_batch = b.compare(Compare::Equal, cur_cmd, zero64);
    let (open_batch, _) = b.block(&[]);
    let (reuse_batch, _) = b.block(&[]);
    let (encode_blit, enc_p) = b.block(&[U64]);
    let [enc] = enc_p[..] else { unreachable!() };
    branch(&mut b, no_batch, open_batch, vec![], reuse_batch, vec![]);

    b.at(open_batch);
    let queue_d = load_off(&mut b, U64, ctx, OFF_MTL_QUEUE);
    let sel_cb_d = load_off(&mut b, U64, ctx, OFF_SEL_CMD_BUF);
    let sel_ce_d = load_off(&mut b, U64, ctx, OFF_SEL_COMP_ENC);
    let sel_ret_d = load_off(&mut b, U64, ctx, OFF_SEL_RETAIN);
    let pool_b = call_c(&mut b, arg_buf_d, ar_push_d, &[]);
    let cmd_d = call_c(&mut b, arg_buf_d, msg_send_d, &[queue_d, sel_cb_d]);
    let cmd_null = b.compare(Compare::Equal, cmd_d, zero64);
    let (open_pop_fail, _) = b.block(&[]);
    let (open_enc, _) = b.block(&[]);
    branch(&mut b, cmd_null, open_pop_fail, vec![], open_enc, vec![]);

    b.at(open_enc);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[cmd_d, sel_ret_d]);
    let enc_d = call_c(&mut b, arg_buf_d, msg_send_d, &[cmd_d, sel_ce_d]);
    let enc_null = b.compare(Compare::Equal, enc_d, zero64);
    let (open_enc_fail, _) = b.block(&[]);
    let (save_batch, _) = b.block(&[]);
    branch(&mut b, enc_null, open_enc_fail, vec![], save_batch, vec![]);

    b.at(open_enc_fail);
    let sel_rel_d = load_off(&mut b, U64, ctx, OFF_SEL_RELEASE);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[cmd_d, sel_rel_d]);
    b.jump(open_pop_fail, vec![]);

    b.at(open_pop_fail);
    let _ = call_c(&mut b, arg_buf_d, ar_pop_d, &[pool_b]);
    b.jump(fail_ret, vec![]);

    b.at(save_batch);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[enc_d, sel_ret_d]);
    let _ = call_c(&mut b, arg_buf_d, ar_pop_d, &[pool_b]);
    store_off(&mut b, ctx, OFF_MTL_BATCH_CMD, cmd_d);
    store_off(&mut b, ctx, OFF_MTL_BATCH_ENC, enc_d);
    store_off(&mut b, ctx, OFF_MTL_BATCH_COUNT, zero64);
    b.jump(encode_blit, vec![enc_d]);

    b.at(reuse_batch);
    let prev_enc = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_ENC);
    b.jump(encode_blit, vec![prev_enc]);

    b.at(encode_blit);
    let blit_pool = call_c(&mut b, arg_buf_d, ar_push_d, &[]);
    let pso_d = load_off(&mut b, U64, ctx, OFF_MTL_BLIT_PSO);
    let sel_spso = load_off(&mut b, U64, ctx, OFF_SEL_SET_PSO);
    let sel_sbuf = load_off(&mut b, U64, ctx, OFF_SEL_SET_BUF);
    let sel_sbytes = load_off(&mut b, U64, ctx, OFF_SEL_SET_BYTES);
    let sel_stex = load_off(&mut b, U64, ctx, OFF_SEL_SET_TEX);
    let sel_disp = load_off(&mut b, U64, ctx, OFF_SEL_DISPATCH);

    let dims_buf = frame(&mut b, 8);
    b.store(dims_buf, width);
    let d4 = at_off(&mut b, dims_buf, 4);
    b.store(d4, height);
    let eight64 = b.int(Bits::B64, 8);

    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[enc, sel_spso, pso_d]);
    let _ = call_c(
        &mut b,
        arg_buf_d,
        msg_send_d,
        &[enc, sel_sbuf, buf_handle, zero64, zero64],
    );
    let _ = call_c(
        &mut b,
        arg_buf_d,
        msg_send_d,
        &[enc, sel_sbytes, dims_buf, eight64, one64],
    );
    let _ = call_c(
        &mut b,
        arg_buf_d,
        msg_send_d,
        &[enc, sel_stex, mtl_tex, zero64],
    );

    let w64_d = b.widen(false, width, Bits::B64);
    let h64_d = b.widen(false, height, Bits::B64);
    let fifteen = b.int(Bits::B64, 15);
    let shift4 = b.int(Bits::B64, 4);
    let sixteen = b.int(Bits::B64, 16);
    let gx_num = b.binary(Binary::Add, w64_d, fifteen);
    let gx = b.binary(Binary::ShiftRightU, gx_num, shift4);
    let gy_num = b.binary(Binary::Add, h64_d, fifteen);
    let gy = b.binary(Binary::ShiftRightU, gy_num, shift4);

    let sizes = frame(&mut b, 48);
    b.store(sizes, gx);
    store_off(&mut b, sizes, 8, gy);
    store_off(&mut b, sizes, 16, one64);
    store_off(&mut b, sizes, 24, sixteen);
    store_off(&mut b, sizes, 32, sixteen);
    store_off(&mut b, sizes, 40, one64);
    let _ = raw(
        &mut b,
        Raw::GpuMtlDispatch,
        vec![msg_send_d, enc, sel_disp, sizes],
    );

    // Commit the current Metal compute+blit batch asynchronously so CPU
    // encoding of frame N+1 overlaps with GPU execution of frame N:
    // 1. End encoding and commit `cmd_cur` immediately so the GPU starts work.
    // 2. Wait for the previous frame's `OFF_MTL_INFLIGHT_CMD` (already running
    //    on the GPU while we encoded this frame), check its status, and release it.
    // 3. Call `waitUntilScheduled` on `cmd_cur` so macOS IOAccelerator establishes
    //    the kernel IOSurface write dependency before IPC sends `surf_id` to the
    //    window server, without blocking the CPU on `waitUntilCompleted`.
    // 4. Store retained `cmd_cur` in `OFF_MTL_INFLIGHT_CMD`.
    let cmd_cur = load_off(&mut b, U64, ctx, OFF_MTL_BATCH_CMD);
    store_off(&mut b, ctx, OFF_MTL_BATCH_CMD, zero64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_ENC, zero64);
    store_off(&mut b, ctx, OFF_MTL_BATCH_COUNT, zero64);

    let sel_end_d = load_off(&mut b, U64, ctx, OFF_SEL_END_ENC);
    let sel_rel_d = load_off(&mut b, U64, ctx, OFF_SEL_RELEASE);
    let sel_com_d = load_off(&mut b, U64, ctx, OFF_SEL_COMMIT);
    let sel_wait_d = load_off(&mut b, U64, ctx, OFF_SEL_WAIT);
    let sel_wait_sched_d = load_off(&mut b, U64, ctx, OFF_SEL_WAIT_SCHED);
    let sel_status_d = load_off(&mut b, U64, ctx, OFF_SEL_STATUS);
    let sel_error_d = load_off(&mut b, U64, ctx, OFF_SEL_ERROR);

    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[enc, sel_end_d]);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[enc, sel_rel_d]);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[cmd_cur, sel_com_d]);

    let prev_cmd = load_off(&mut b, U64, ctx, OFF_MTL_INFLIGHT_CMD);
    let has_prev = b.compare(Compare::LessU, zero64, prev_cmd);
    let (wait_prev_blk, _) = b.block(&[]);
    let (sched_cur_blk, _) = b.block(&[]);
    branch(
        &mut b,
        has_prev,
        wait_prev_blk,
        vec![],
        sched_cur_blk,
        vec![],
    );

    b.at(wait_prev_blk);
    store_off(&mut b, ctx, OFF_MTL_INFLIGHT_CMD, zero64);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[prev_cmd, sel_wait_d]);
    let prev_status = call_c(&mut b, arg_buf_d, msg_send_d, &[prev_cmd, sel_status_d]);
    let err_status_d = b.int(Bits::B64, MTL_CMD_BUF_STATUS_ERROR);
    let is_prev_err = b.compare(Compare::Equal, prev_status, err_status_d);
    let (prev_err_blk, _) = b.block(&[]);
    let (rel_prev_blk, _) = b.block(&[]);
    branch(
        &mut b,
        is_prev_err,
        prev_err_blk,
        vec![],
        rel_prev_blk,
        vec![],
    );

    b.at(prev_err_blk);
    let prev_err_obj = call_c(&mut b, arg_buf_d, msg_send_d, &[prev_cmd, sel_error_d]);
    let err_exec_d = b.int(Bits::B64, MTL_ERR_CMD_EXEC);
    let _ = b.call(fail_metal_fn, vec![ctx, err_exec_d, prev_err_obj], &[]);
    b.jump(rel_prev_blk, vec![]);

    b.at(rel_prev_blk);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[prev_cmd, sel_rel_d]);
    b.jump(sched_cur_blk, vec![]);

    b.at(sched_cur_blk);
    let _ = call_c(&mut b, arg_buf_d, msg_send_d, &[cmd_cur, sel_wait_sched_d]);
    store_off(&mut b, ctx, OFF_MTL_INFLIGHT_CMD, cmd_cur);
    let _ = call_c(&mut b, arg_buf_d, ar_pop_d, &[blit_pool]);

    let sid64 = b.widen(false, surf_id, Bits::B64);
    let kind_shifted = b.int(
        Bits::B64,
        u64::from(super::window::SHARED_SURFACE_IOSURFACE) << 32,
    );
    let packed = b.binary(Binary::Or, kind_shifted, sid64);
    b.ret(vec![packed]);

    b.at(fail_ret);
    b.ret(vec![zero64]);

    b.finish(&[U64])
}
