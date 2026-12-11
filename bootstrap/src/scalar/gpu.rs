//! Scalar runtime helpers for native GPU compute dispatch over the GPU channel
//! (`GPU_FD = 100`).
//!
//! Written once in scalar IR so every native target shares the exact same wire
//! protocol client without target-specific assembly. Before touching `GPU_FD`,
//! `is_enabled()` verifies that `SMITH_GPU_FD=1` is present in the process
//! environment (which only `smith run` sets when it attaches a GPU server).
//! In standalone `smith build` binaries, `smith test`, Windows, or headless
//! runs without a GPU server, `is_enabled()` returns `0` immediately without
//! touching any file descriptor, falling back cleanly to the compiled CPU code.

use super::{Binary, Bits, Builder, Compare, Function, Op, Raw, System, Type, Value};
use crate::target::gpu_runtime::{
    BINDING_RESIDENT, GPU_FD, OP_CHECK_KERNEL, OP_DISPATCH, OP_DOWNLOAD, OP_DOWNLOAD_PEEK, OP_FREE,
    OP_UPLOAD, OUT_RESIDENT,
};

const ADDR: Type = Type::Address;
const U64: Type = Type::Int(Bits::B64);
const U32: Type = Type::Int(Bits::B32);
const U8: Type = Type::Int(Bits::B8);

fn frame(b: &mut Builder, bytes: u64) -> Value {
    b.emit(Op::Frame { bytes }, &[ADDR])[0]
}

fn raw(b: &mut Builder, call: Raw, args: Vec<Value>) -> Value {
    b.emit(
        Op::System {
            call: System::Raw(call),
            args,
        },
        &[U64],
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

fn store_bytes(b: &mut Builder, base: Value, bytes: &[u8]) {
    for (i, &byte) in bytes.iter().enumerate() {
        let addr = at_off(b, base, i as u64);
        let v = b.int(Bits::B8, u64::from(byte));
        b.store(addr, v);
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

/// Returns `1` iff `SMITH_GPU_FD=1` is present in the process environment,
/// ensuring standalone binaries and no-GPU runs never touch `GPU_FD`.
pub(super) fn is_enabled() -> Function {
    let mut b = Builder::new();
    let (macos_blk, _) = b.block(&[]);
    let (check_linux_blk, _) = b.block(&[]);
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
    let (close_yes_blk, _) = b.block(&[]);
    let (close_no_blk, _) = b.block(&[]);
    let (yes_blk, _) = b.block(&[]);
    let (no_blk, _) = b.block(&[]);

    let kind = raw(&mut b, Raw::Kind, vec![]);
    let one64 = b.int(Bits::B64, 1);
    let is_macos = b.compare(Compare::Equal, kind, one64);
    branch(&mut b, is_macos, macos_blk, vec![], check_linux_blk, vec![]);

    // macOS: call getenv("SMITH_GPU_FD") and verify non-null (and not -ENOSYS).
    b.at(macos_blk);
    let env_name = frame(&mut b, 16);
    store_bytes(&mut b, env_name, b"SMITH_GPU_FD\0");
    let ptr = raw(&mut b, Raw::GpuGetenv, vec![env_name]);
    let zero_mac = b.int(Bits::B64, 0);
    let is_null = b.compare(Compare::Equal, ptr, zero_mac);
    let (mac_not_null, _) = b.block(&[]);
    branch(&mut b, is_null, no_blk, vec![], mac_not_null, vec![]);

    b.at(mac_not_null);
    let enosys = b.int(Bits::B64, (-38i64) as u64);
    let is_enosys = b.compare(Compare::Equal, ptr, enosys);
    branch(&mut b, is_enosys, no_blk, vec![], yes_blk, vec![]);

    // Linux (x86_64 = 0, aarch64 = 3): read /proc/self/environ and scan for an entry matching "SMITH_GPU_FD=1\0".
    b.at(check_linux_blk);
    let two_k = b.int(Bits::B64, 2);
    let is_windows = b.compare(Compare::Equal, kind, two_k);
    branch(&mut b, is_windows, no_blk, vec![], linux_blk, vec![]);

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
    let needle = frame(&mut b, 16);
    const NEEDLE: &[u8] = b"SMITH_GPU_FD=1\0";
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
    branch(&mut b, is_skipping, skip_blk, vec![], cmp_blk, vec![]);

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
    let needle_len = b.int(Bits::B64, NEEDLE.len() as u64);
    let full = b.compare(Compare::Equal, next_m, needle_len);
    let next_idx2 = b.binary(Binary::Add, idx, step2);
    branch(
        &mut b,
        full,
        close_yes_blk,
        vec![],
        scan_loop,
        vec![next_idx2, next_m],
    );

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

/// Writes `len` bytes from `ptr` to `GPU_FD`, retrying on `-EINTR` (`-4`).
/// Returns `1` on success, `0` on failure / closed channel.
pub(super) fn write_all() -> Function {
    let mut b = Builder::new();
    let [ptr0, len0] = b.params(&[ADDR, U64])[..] else {
        unreachable!()
    };
    let (loop_blk, loop_params) = b.block(&[ADDR, U64]);
    let [cur_ptr, rem] = loop_params[..] else {
        unreachable!()
    };
    let (body_blk, _) = b.block(&[]);
    let (err_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    b.jump(loop_blk, vec![ptr0, len0]);

    b.at(loop_blk);
    let zero = b.int(Bits::B64, 0);
    let done = b.compare(Compare::Equal, rem, zero);
    branch(&mut b, done, ok_blk, vec![], body_blk, vec![]);

    b.at(body_blk);
    let fd = b.int(Bits::B64, GPU_FD as u64);
    let n = raw(&mut b, Raw::GpuWrite, vec![fd, cur_ptr, rem]);
    let zero2 = b.int(Bits::B64, 0);
    let pos = b.compare(Compare::LessS, zero2, n);
    let (adv_blk, _) = b.block(&[]);
    branch(&mut b, pos, adv_blk, vec![], err_blk, vec![]);

    b.at(adv_blk);
    let next_ptr = b.binary(Binary::Add, cur_ptr, n);
    let next_rem = b.binary(Binary::Sub, rem, n);
    b.jump(loop_blk, vec![next_ptr, next_rem]);

    b.at(err_blk);
    let eintr = b.int(Bits::B64, (-4i64) as u64);
    let is_eintr = b.compare(Compare::Equal, n, eintr);
    branch(
        &mut b,
        is_eintr,
        loop_blk,
        vec![cur_ptr, rem],
        fail_blk,
        vec![],
    );

    b.at(ok_blk);
    let one = b.int(Bits::B8, 1);
    b.ret(vec![one]);

    b.at(fail_blk);
    let z8 = b.int(Bits::B8, 0);
    b.ret(vec![z8]);

    b.finish(&[U8])
}

/// Reads `len` bytes into `ptr` from `GPU_FD`, retrying on `-EINTR` (`-4`).
/// Returns `1` on success, `0` on EOF / error.
pub(super) fn read_all() -> Function {
    let mut b = Builder::new();
    let [ptr0, len0] = b.params(&[ADDR, U64])[..] else {
        unreachable!()
    };
    let (loop_blk, loop_params) = b.block(&[ADDR, U64]);
    let [cur_ptr, rem] = loop_params[..] else {
        unreachable!()
    };
    let (body_blk, _) = b.block(&[]);
    let (err_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    b.jump(loop_blk, vec![ptr0, len0]);

    b.at(loop_blk);
    let zero = b.int(Bits::B64, 0);
    let done = b.compare(Compare::Equal, rem, zero);
    branch(&mut b, done, ok_blk, vec![], body_blk, vec![]);

    b.at(body_blk);
    let fd = b.int(Bits::B64, GPU_FD as u64);
    let n = raw(&mut b, Raw::GpuRead, vec![fd, cur_ptr, rem]);
    let zero2 = b.int(Bits::B64, 0);
    let pos = b.compare(Compare::LessS, zero2, n);
    let (adv_blk, _) = b.block(&[]);
    branch(&mut b, pos, adv_blk, vec![], err_blk, vec![]);

    b.at(adv_blk);
    let next_ptr = b.binary(Binary::Add, cur_ptr, n);
    let next_rem = b.binary(Binary::Sub, rem, n);
    b.jump(loop_blk, vec![next_ptr, next_rem]);

    b.at(err_blk);
    let eintr = b.int(Bits::B64, (-4i64) as u64);
    let is_eintr = b.compare(Compare::Equal, n, eintr);
    branch(
        &mut b,
        is_eintr,
        loop_blk,
        vec![cur_ptr, rem],
        fail_blk,
        vec![],
    );

    b.at(ok_blk);
    let one = b.int(Bits::B8, 1);
    b.ret(vec![one]);

    b.at(fail_blk);
    let z8 = b.int(Bits::B8, 0);
    b.ret(vec![z8]);

    b.finish(&[U8])
}

/// Uploads `byte_len` bytes from `data_ptr` into a persistent GPU buffer.
/// Returns non-zero `handle: u64` on success, or `0` on CPU fallback.
pub(super) fn upload(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [data_ptr, byte_len] = b.params(&[ADDR, U64])[..] else {
        unreachable!()
    };
    let (fail_blk, _) = b.block(&[]);
    let (enabled_blk, _) = b.block(&[]);
    let (send_data, _) = b.block(&[]);
    let (read_resp, _) = b.block(&[]);
    let (check_status, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);

    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, enabled_blk, vec![], fail_blk, vec![]);

    b.at(enabled_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_UPLOAD));
    let len32 = b.narrow(byte_len, Bits::B32);
    b.store(hdr, op);
    let hdr4 = at_off(&mut b, hdr, 4);
    b.store(hdr4, len32);

    let eight = b.int(Bits::B64, 8);
    let ok1 = b.call(write_fn, vec![hdr, eight], &[U8])[0];
    branch(&mut b, ok1, send_data, vec![], fail_blk, vec![]);

    b.at(send_data);
    let ok2 = b.call(write_fn, vec![data_ptr, byte_len], &[U8])[0];
    branch(&mut b, ok2, read_resp, vec![], fail_blk, vec![]);

    b.at(read_resp);
    let twelve = b.int(Bits::B64, 12);
    let ok3 = b.call(read_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok3, check_status, vec![], fail_blk, vec![]);

    b.at(check_status);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, ok_blk, vec![], fail_blk, vec![]);

    b.at(ok_blk);
    let id_addr = at_off(&mut b, hdr, 4);
    let handle = b.load(U64, id_addr);
    b.ret(vec![handle]);

    b.at(fail_blk);
    let zero64 = b.int(Bits::B64, 0);
    b.ret(vec![zero64]);

    b.finish(&[U64])
}

/// Downloads `byte_len` bytes from persistent GPU buffer `handle` into `dst_ptr`.
/// If `free_after != 0`, destroys the GPU buffer after reading.
/// Returns `1` on success, `0` on failure / CPU fallback.
pub(super) fn download(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [handle, dst_ptr, byte_len, free_after] = b.params(&[U64, ADDR, U64, U8])[..] else {
        unreachable!()
    };
    let (fail_blk, _) = b.block(&[]);
    let (check_en_blk, _) = b.block(&[]);
    let (send_req, _) = b.block(&[]);
    let (read_status, _) = b.block(&[]);
    let (check_status, _) = b.block(&[]);
    let (read_bytes, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, handle, zero64);
    branch(&mut b, is_zero, fail_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_req, vec![], fail_blk, vec![]);

    b.at(send_req);
    let hdr = frame(&mut b, 16);
    let op_free = b.int(Bits::B32, u64::from(OP_DOWNLOAD));
    let op_peek = b.int(Bits::B32, u64::from(OP_DOWNLOAD_PEEK));
    let op = b.choose(free_after, op_free, op_peek);
    let len32 = b.narrow(byte_len, Bits::B32);
    b.store(hdr, op);
    let off4 = at_off(&mut b, hdr, 4);
    b.store(off4, handle);
    let off12 = at_off(&mut b, hdr, 12);
    b.store(off12, len32);

    let sixteen = b.int(Bits::B64, 16);
    let ok1 = b.call(write_fn, vec![hdr, sixteen], &[U8])[0];
    branch(&mut b, ok1, read_status, vec![], fail_blk, vec![]);

    b.at(read_status);
    let four = b.int(Bits::B64, 4);
    let ok2 = b.call(read_fn, vec![hdr, four], &[U8])[0];
    branch(&mut b, ok2, check_status, vec![], fail_blk, vec![]);

    b.at(check_status);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, read_bytes, vec![], fail_blk, vec![]);

    b.at(read_bytes);
    let ok3 = b.call(read_fn, vec![dst_ptr, byte_len], &[U8])[0];
    b.ret(vec![ok3]);

    b.at(fail_blk);
    let z8 = b.int(Bits::B8, 0);
    b.ret(vec![z8]);

    b.finish(&[U8])
}

/// Frees persistent GPU buffer `handle` if non-zero.
pub(super) fn free(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [handle] = b.params(&[U64])[..] else {
        unreachable!()
    };
    let (done_blk, _) = b.block(&[]);
    let (check_en_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, handle, zero64);
    branch(&mut b, is_zero, done_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], done_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_FREE));
    b.store(hdr, op);
    let off4 = at_off(&mut b, hdr, 4);
    b.store(off4, handle);
    let twelve = b.int(Bits::B64, 12);
    let ok1 = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8]);
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

/// Dispatches compiled GPU kernel `kernel_id` (registering its embedded
/// SPIR-V/MSL blob on first use).
///
/// Parameters:
/// - `kernel_id: u32`
/// - `blob_ptr: Address` — points to `[spirv_len: u32][msl_len: u32][spirv_blob][msl_blob]`
/// - `bindings_ptr: Address` — array of `binding_count` 24-byte entries:
///   `[kind: u32, pad: u32, ptr_or_id: Address/u64, byte_len: u64]`
/// - `binding_count: u64`
/// - `out_mode: u32` (`OUT_INLINE = 0` or `OUT_RESIDENT = 1`)
/// - `out_ptr: Address` (destination buffer when `out_mode == OUT_INLINE`)
/// - `out_bytes: u64`
///
/// Returns `(ok: u8, out_handle: u64)`.
pub(super) fn dispatch(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [
        kernel_id,
        blob_ptr,
        bindings_ptr,
        binding_count,
        out_mode,
        out_ptr,
        out_bytes,
    ] = b.params(&[U32, ADDR, ADDR, U64, U32, ADDR, U64])[..]
    else {
        unreachable!()
    };

    let hdr = frame(&mut b, 24);
    let (fail_blk, _) = b.block(&[]);
    let (enabled_blk, _) = b.block(&[]);
    let (read_cached_blk, _) = b.block(&[]);
    let (branch_cached_blk, _) = b.block(&[]);
    let (reg_blk, _) = b.block(&[]);
    let (reg_send_blk, _) = b.block(&[]);
    let (reg_read_blk, _) = b.block(&[]);
    let (reg_check_blk, _) = b.block(&[]);
    let (send_disp_hdr, _) = b.block(&[]);
    let (bind_loop, bind_params) = b.block(&[U64]);
    let [bi] = bind_params[..] else {
        unreachable!()
    };
    let (bind_body, _) = b.block(&[]);
    let (bind_after_hdr, _) = b.block(&[]);
    let (bind_send_inline, _) = b.block(&[]);
    let (bind_next, _) = b.block(&[]);
    let (read_status_blk, _) = b.block(&[]);
    let (check_status_blk, _) = b.block(&[]);
    let (read_out_res_blk, _) = b.block(&[]);
    let (read_out_res_ok, _) = b.block(&[]);
    let (read_out_inline_blk, _) = b.block(&[]);
    let (read_out_inline_ok, _) = b.block(&[]);

    // 0. Guard: never touch GPU_FD unless SMITH_GPU_FD=1 is set.
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, enabled_blk, vec![], fail_blk, vec![]);

    // 1. OP_CHECK_KERNEL(kernel_id)
    b.at(enabled_blk);
    let op_chk = b.int(Bits::B32, u64::from(OP_CHECK_KERNEL));
    b.store(hdr, op_chk);
    let hdr4 = at_off(&mut b, hdr, 4);
    b.store(hdr4, kernel_id);
    let eight = b.int(Bits::B64, 8);
    let ok_chk_w = b.call(write_fn, vec![hdr, eight], &[U8])[0];
    branch(&mut b, ok_chk_w, read_cached_blk, vec![], fail_blk, vec![]);

    b.at(read_cached_blk);
    let four = b.int(Bits::B64, 4);
    let ok_chk_r = b.call(read_fn, vec![hdr, four], &[U8])[0];
    branch(
        &mut b,
        ok_chk_r,
        branch_cached_blk,
        vec![],
        fail_blk,
        vec![],
    );

    b.at(branch_cached_blk);
    let cached = b.load(U32, hdr);
    let zero32 = b.int(Bits::B32, 0);
    let not_cached = b.compare(Compare::Equal, cached, zero32);
    branch(&mut b, not_cached, reg_blk, vec![], send_disp_hdr, vec![]);

    // 2. OP_REGISTER_KERNEL using embedded SPIR-V (Linux/Windows) or MSL (macOS).
    b.at(reg_blk);
    let spirv_len32 = b.load(U32, blob_ptr);
    let msl_len_addr = at_off(&mut b, blob_ptr, 4);
    let msl_len32 = b.load(U32, msl_len_addr);
    let spirv_len = b.widen(false, spirv_len32, Bits::B64);
    let msl_len = b.widen(false, msl_len32, Bits::B64);
    let kind = raw(&mut b, Raw::Kind, vec![]);
    let one64 = b.int(Bits::B64, 1);
    let is_macos = b.compare(Compare::Equal, kind, one64);
    let spirv_ptr = at_off(&mut b, blob_ptr, 8);
    let msl_ptr = b.binary(Binary::Add, spirv_ptr, spirv_len);
    let payload_ptr = b.choose(is_macos, msl_ptr, spirv_ptr);
    let payload_len = b.choose(is_macos, msl_len, spirv_len);
    let zero64 = b.int(Bits::B64, 0);
    let empty_payload = b.compare(Compare::Equal, payload_len, zero64);
    branch(
        &mut b,
        empty_payload,
        fail_blk,
        vec![],
        reg_send_blk,
        vec![],
    );

    b.at(reg_send_blk);
    let ok_reg_w = b.call(write_fn, vec![payload_ptr, payload_len], &[U8])[0];
    branch(&mut b, ok_reg_w, reg_read_blk, vec![], fail_blk, vec![]);

    b.at(reg_read_blk);
    let four2 = b.int(Bits::B64, 4);
    let ok_reg_r = b.call(read_fn, vec![hdr, four2], &[U8])[0];
    branch(&mut b, ok_reg_r, reg_check_blk, vec![], fail_blk, vec![]);

    b.at(reg_check_blk);
    let reg_ok = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_reg_ok = b.compare(Compare::Equal, reg_ok, one32);
    branch(&mut b, is_reg_ok, send_disp_hdr, vec![], fail_blk, vec![]);

    // 3. OP_DISPATCH header (20 bytes).
    b.at(send_disp_hdr);
    let op_disp = b.int(Bits::B32, u64::from(OP_DISPATCH));
    let bc32 = b.narrow(binding_count, Bits::B32);
    let ob32 = b.narrow(out_bytes, Bits::B32);
    b.store(hdr, op_disp);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, kernel_id);
    let h8 = at_off(&mut b, hdr, 8);
    b.store(h8, bc32);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, out_mode);
    let h16 = at_off(&mut b, hdr, 16);
    b.store(h16, ob32);
    let twenty = b.int(Bits::B64, 20);
    let ok_dh = b.call(write_fn, vec![hdr, twenty], &[U8])[0];
    let z64_start = b.int(Bits::B64, 0);
    branch(&mut b, ok_dh, bind_loop, vec![z64_start], fail_blk, vec![]);

    // 4. Stream each input binding.
    b.at(bind_loop);
    let more = b.compare(Compare::LessU, bi, binding_count);
    branch(&mut b, more, bind_body, vec![], read_status_blk, vec![]);

    b.at(bind_body);
    let stride = b.int(Bits::B64, 24);
    let off = b.binary(Binary::Mul, bi, stride);
    let entry_addr = b.binary(Binary::Add, bindings_ptr, off);
    let bkind = b.load(U32, entry_addr);
    let ptr_or_id_addr = at_off(&mut b, entry_addr, 8);
    let id_val = b.load(U64, ptr_or_id_addr);
    let blen_addr = at_off(&mut b, entry_addr, 16);
    let blen = b.load(U64, blen_addr);

    let res_kind = b.int(Bits::B32, u64::from(BINDING_RESIDENT));
    let is_res = b.compare(Compare::Equal, bkind, res_kind);
    let len_or_id = b.choose(is_res, id_val, blen);
    b.store(hdr, bkind);
    let bh4 = at_off(&mut b, hdr, 4);
    b.store(bh4, len_or_id);
    let twelve = b.int(Bits::B64, 12);
    let ok_bh = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok_bh, bind_after_hdr, vec![], fail_blk, vec![]);

    b.at(bind_after_hdr);
    branch(&mut b, is_res, bind_next, vec![], bind_send_inline, vec![]);

    b.at(bind_send_inline);
    let data_addr = b.load(ADDR, ptr_or_id_addr);
    let ok_bi = b.call(write_fn, vec![data_addr, blen], &[U8])[0];
    branch(&mut b, ok_bi, bind_next, vec![], fail_blk, vec![]);

    b.at(bind_next);
    let step = b.int(Bits::B64, 1);
    let next_bi = b.binary(Binary::Add, bi, step);
    b.jump(bind_loop, vec![next_bi]);

    // 5. Read status and output payload.
    b.at(read_status_blk);
    let four3 = b.int(Bits::B64, 4);
    let ok_sr = b.call(read_fn, vec![hdr, four3], &[U8])[0];
    branch(&mut b, ok_sr, check_status_blk, vec![], fail_blk, vec![]);

    b.at(check_status_blk);
    let status = b.load(U32, hdr);
    let one32_2 = b.int(Bits::B32, 1);
    let status_ok = b.compare(Compare::Equal, status, one32_2);
    let (out_branch_blk, _) = b.block(&[]);
    branch(&mut b, status_ok, out_branch_blk, vec![], fail_blk, vec![]);

    b.at(out_branch_blk);
    let out_res_const = b.int(Bits::B32, u64::from(OUT_RESIDENT));
    let is_out_res = b.compare(Compare::Equal, out_mode, out_res_const);
    branch(
        &mut b,
        is_out_res,
        read_out_res_blk,
        vec![],
        read_out_inline_blk,
        vec![],
    );

    b.at(read_out_res_blk);
    let eight2 = b.int(Bits::B64, 8);
    let ok_oh = b.call(read_fn, vec![hdr, eight2], &[U8])[0];
    branch(&mut b, ok_oh, read_out_res_ok, vec![], fail_blk, vec![]);

    b.at(read_out_res_ok);
    let out_handle = b.load(U64, hdr);
    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8, out_handle]);

    b.at(read_out_inline_blk);
    let ok_ob = b.call(read_fn, vec![out_ptr, out_bytes], &[U8])[0];
    branch(&mut b, ok_ob, read_out_inline_ok, vec![], fail_blk, vec![]);

    b.at(read_out_inline_ok);
    let one8_2 = b.int(Bits::B8, 1);
    let z64_2 = b.int(Bits::B64, 0);
    b.ret(vec![one8_2, z64_2]);

    b.at(fail_blk);
    let z8 = b.int(Bits::B8, 0);
    let z64_3 = b.int(Bits::B64, 0);
    b.ret(vec![z8, z64_3]);

    b.finish(&[U8, U64])
}
