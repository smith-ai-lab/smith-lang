//! Scalar runtime helpers for native windowing & GPU graphics presentation
//! over the window channel (`WINDOW_FD = 101`).
//!
//! Written once in scalar IR so every native target shares the exact same wire
//! protocol client without target-specific assembly. Before touching
//! `WINDOW_FD`, `is_enabled()` verifies that `SMITH_WINDOW_FD=1` is present in
//! the process environment (which only `smith run` sets when it attaches a
//! host window server). In standalone `smith build` binaries, `smith test`,
//! evaluator runs, or headless runs without a display server, `is_enabled()`
//! returns `0` immediately without touching any file descriptor, falling back
//! cleanly (returning `.close` from `next_event`).

use super::{Binary, Bits, Builder, Compare, FloatBits, Function, Op, Raw, System, Type, Value};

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

const ADDR: Type = Type::Address;
const U64: Type = Type::Int(Bits::B64);
const U32: Type = Type::Int(Bits::B32);
const U8: Type = Type::Int(Bits::B8);
const F32: Type = Type::Float(FloatBits::F32);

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

/// Returns `1` iff `SMITH_WINDOW_FD=1` is present in the process environment,
/// ensuring standalone binaries and headless runs never touch `WINDOW_FD`.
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

    // macOS: call getenv("SMITH_WINDOW_FD") and verify non-null (and not -ENOSYS).
    b.at(macos_blk);
    let env_name = frame(&mut b, 24);
    store_bytes(&mut b, env_name, b"SMITH_WINDOW_FD\0");
    let ptr = raw(&mut b, Raw::GpuGetenv, vec![env_name]);
    let zero_mac = b.int(Bits::B64, 0);
    let is_null = b.compare(Compare::Equal, ptr, zero_mac);
    let (mac_not_null, _) = b.block(&[]);
    branch(&mut b, is_null, no_blk, vec![], mac_not_null, vec![]);

    b.at(mac_not_null);
    let enosys = b.int(Bits::B64, (-38i64) as u64);
    let is_enosys = b.compare(Compare::Equal, ptr, enosys);
    branch(&mut b, is_enosys, no_blk, vec![], yes_blk, vec![]);

    // Linux (x86_64 = 0, aarch64 = 3): read /proc/self/environ and scan for "SMITH_WINDOW_FD=1\0".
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
    let needle = frame(&mut b, 24);
    const NEEDLE: &[u8] = b"SMITH_WINDOW_FD=1\0";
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

/// Writes `len` bytes from `ptr` to `WINDOW_FD`, retrying on `-EINTR` (`-4`).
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
    let fd = b.int(Bits::B64, WINDOW_FD as u64);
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

/// Reads `len` bytes into `ptr` from `WINDOW_FD`, retrying on `-EINTR` (`-4`).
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
    let fd = b.int(Bits::B64, WINDOW_FD as u64);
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

/// `OP_WIN_CREATE(title_ptr, title_len, width, height) -> win_id: u64` (`0` on fallback/error).
pub(super) fn create(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [title_ptr, title_len, width, height] = b.params(&[ADDR, U64, U32, U32])[..] else {
        unreachable!()
    };
    let (enabled_blk, _) = b.block(&[]);
    let (send_title_blk, _) = b.block(&[]);
    let (read_resp_blk, _) = b.block(&[]);
    let (check_status_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, enabled_blk, vec![], fail_blk, vec![]);

    b.at(enabled_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_WIN_CREATE));
    let tlen32 = b.narrow(title_len, Bits::B32);
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, width);
    let h8 = at_off(&mut b, hdr, 8);
    b.store(h8, height);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, tlen32);
    let sixteen = b.int(Bits::B64, 16);
    let ok1 = b.call(write_fn, vec![hdr, sixteen], &[U8])[0];
    branch(&mut b, ok1, send_title_blk, vec![], fail_blk, vec![]);

    b.at(send_title_blk);
    let ok2 = b.call(write_fn, vec![title_ptr, title_len], &[U8])[0];
    branch(&mut b, ok2, read_resp_blk, vec![], fail_blk, vec![]);

    b.at(read_resp_blk);
    let twelve = b.int(Bits::B64, 12);
    let ok3 = b.call(read_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok3, check_status_blk, vec![], fail_blk, vec![]);

    b.at(check_status_blk);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, ok_blk, vec![], fail_blk, vec![]);

    b.at(ok_blk);
    let id_addr = at_off(&mut b, hdr, 4);
    let win_id = b.load(U64, id_addr);
    b.ret(vec![win_id]);

    b.at(fail_blk);
    let zero64 = b.int(Bits::B64, 0);
    b.ret(vec![zero64]);

    b.finish(&[U64])
}

/// Helper for simple `(win_id: u64) -> ()` RPCs (`OP_WIN_CLOSE`, `OP_WIN_REQUEST_REDRAW`, `OP_WIN_END_FRAME`).
fn simple_win_op(opcode: u32, enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [win_id] = b.params(&[U64])[..] else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, win_id, zero64);
    branch(&mut b, is_zero, done_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], done_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(opcode));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, win_id);
    let twelve = b.int(Bits::B64, 12);
    let ok1 = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8])[0];
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

pub(super) fn close(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    simple_win_op(OP_WIN_CLOSE, enabled_fn, write_fn, read_fn)
}

pub(super) fn request_redraw(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    simple_win_op(OP_WIN_REQUEST_REDRAW, enabled_fn, write_fn, read_fn)
}

pub(super) fn end_frame(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    simple_win_op(OP_WIN_END_FRAME, enabled_fn, write_fn, read_fn)
}

/// `OP_WIN_NEXT_EVENT(win_id, out_buf)`: writes 5 `u32` words `[tag, a, b, c, d]`
/// into `out_buf`. On fallback, `win_id == 0`, or IPC error/EOF, writes `tag = 0` (`.close`).
pub(super) fn next_event(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [win_id, out_buf] = b.params(&[U64, ADDR])[..] else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (fallback_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, win_id, zero64);
    branch(&mut b, is_zero, fallback_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], fallback_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_WIN_NEXT_EVENT));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, win_id);
    let twelve = b.int(Bits::B64, 12);
    let ok1 = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], fallback_blk, vec![]);

    b.at(read_blk);
    let twenty = b.int(Bits::B64, 20);
    let ok2 = b.call(read_fn, vec![out_buf, twenty], &[U8])[0];
    branch(&mut b, ok2, done_blk, vec![], fallback_blk, vec![]);

    b.at(fallback_blk);
    let zero32 = b.int(Bits::B32, 0);
    b.store(out_buf, zero32);
    let o4 = at_off(&mut b, out_buf, 4);
    b.store(o4, zero32);
    let o8 = at_off(&mut b, out_buf, 8);
    b.store(o8, zero32);
    let o12 = at_off(&mut b, out_buf, 12);
    b.store(o12, zero32);
    let o16 = at_off(&mut b, out_buf, 16);
    b.store(o16, zero32);
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

/// `OP_WIN_BEGIN_FRAME(win_id, dim_buf) -> ok: u8`.
/// Writes `[width: u32, height: u32]` to `dim_buf` and returns `1` on success,
/// or `0` on fallback / error.
pub(super) fn begin_frame(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [win_id, dim_buf] = b.params(&[U64, ADDR])[..] else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (check_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, win_id, zero64);
    branch(&mut b, is_zero, fail_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], fail_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_WIN_BEGIN_FRAME));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, win_id);
    let twelve = b.int(Bits::B64, 12);
    let ok1 = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], fail_blk, vec![]);

    b.at(read_blk);
    let twelve2 = b.int(Bits::B64, 12);
    let ok2 = b.call(read_fn, vec![hdr, twelve2], &[U8])[0];
    branch(&mut b, ok2, check_blk, vec![], fail_blk, vec![]);

    b.at(check_blk);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, ok_blk, vec![], fail_blk, vec![]);

    b.at(ok_blk);
    let w_addr = at_off(&mut b, hdr, 4);
    let w = b.load(U32, w_addr);
    let h_addr = at_off(&mut b, hdr, 8);
    let h = b.load(U32, h_addr);
    b.store(dim_buf, w);
    let d4 = at_off(&mut b, dim_buf, 4);
    b.store(d4, h);
    let one8 = b.int(Bits::B8, 1);
    b.ret(vec![one8]);

    b.at(fail_blk);
    let zero8 = b.int(Bits::B8, 0);
    b.ret(vec![zero8]);

    b.finish(&[U8])
}

/// `OP_WIN_CLEAR(r, g, b, a) -> ()`.
pub(super) fn clear(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [r, g, bl, a] = b.params(&[F32, F32, F32, F32])[..] else {
        unreachable!()
    };
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], done_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 24);
    let op = b.int(Bits::B32, u64::from(OP_WIN_CLEAR));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, r);
    let h8 = at_off(&mut b, hdr, 8);
    b.store(h8, g);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, bl);
    let h16 = at_off(&mut b, hdr, 16);
    b.store(h16, a);
    let twenty = b.int(Bits::B64, 20);
    let ok1 = b.call(write_fn, vec![hdr, twenty], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8])[0];
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

/// `OP_WIN_UPLOAD_MESH(ptr, byte_len, vertex_count) -> mesh_id: u64` (`0` on fallback/error).
pub(super) fn upload_mesh(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [ptr, byte_len, vertex_count] = b.params(&[ADDR, U64, U32])[..] else {
        unreachable!()
    };
    let (send_hdr_blk, _) = b.block(&[]);
    let (send_data_blk, _) = b.block(&[]);
    let (read_resp_blk, _) = b.block(&[]);
    let (check_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_hdr_blk, vec![], fail_blk, vec![]);

    b.at(send_hdr_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_WIN_UPLOAD_MESH));
    let blen32 = b.narrow(byte_len, Bits::B32);
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, vertex_count);
    let h8 = at_off(&mut b, hdr, 8);
    b.store(h8, blen32);
    let twelve = b.int(Bits::B64, 12);
    let ok1 = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok1, send_data_blk, vec![], fail_blk, vec![]);

    b.at(send_data_blk);
    let ok2 = b.call(write_fn, vec![ptr, byte_len], &[U8])[0];
    branch(&mut b, ok2, read_resp_blk, vec![], fail_blk, vec![]);

    b.at(read_resp_blk);
    let twelve2 = b.int(Bits::B64, 12);
    let ok3 = b.call(read_fn, vec![hdr, twelve2], &[U8])[0];
    branch(&mut b, ok3, check_blk, vec![], fail_blk, vec![]);

    b.at(check_blk);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, ok_blk, vec![], fail_blk, vec![]);

    b.at(ok_blk);
    let id_addr = at_off(&mut b, hdr, 4);
    let mesh_id = b.load(U64, id_addr);
    b.ret(vec![mesh_id]);

    b.at(fail_blk);
    let zero64 = b.int(Bits::B64, 0);
    b.ret(vec![zero64]);

    b.finish(&[U64])
}

/// `OP_WIN_REGISTER_PIPELINE(blob_ptr) -> pipeline_id: u64` (`0` on fallback/error).
/// `blob_ptr` points to `[spirv_len: u32][msl_len: u32][spirv_blob][msl_blob]`
/// where each blob begins with `OP_WIN_REGISTER_PIPELINE`.
pub(super) fn register_pipeline(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [blob_ptr] = b.params(&[ADDR])[..] else {
        unreachable!()
    };
    let (select_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (check_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, select_blk, vec![], fail_blk, vec![]);

    b.at(select_blk);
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
    let empty = b.compare(Compare::Equal, payload_len, zero64);
    branch(&mut b, empty, fail_blk, vec![], send_blk, vec![]);

    b.at(send_blk);
    let ok1 = b.call(write_fn, vec![payload_ptr, payload_len], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], fail_blk, vec![]);

    b.at(read_blk);
    let hdr = frame(&mut b, 16);
    let twelve = b.int(Bits::B64, 12);
    let ok2 = b.call(read_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok2, check_blk, vec![], fail_blk, vec![]);

    b.at(check_blk);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, ok_blk, vec![], fail_blk, vec![]);

    b.at(ok_blk);
    let id_addr = at_off(&mut b, hdr, 4);
    let pipe_id = b.load(U64, id_addr);
    b.ret(vec![pipe_id]);

    b.at(fail_blk);
    let zero64_2 = b.int(Bits::B64, 0);
    b.ret(vec![zero64_2]);

    b.finish(&[U64])
}

/// `OP_WIN_DRAW(pipeline_id, mesh_id, uniform_ptr, uniform_len) -> ()`.
pub(super) fn draw(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [pipeline_id, mesh_id, uniform_ptr, uniform_len] = b.params(&[U64, U64, ADDR, U32])[..]
    else {
        unreachable!()
    };
    let (check_mesh_blk, _) = b.block(&[]);
    let (check_en_blk, _) = b.block(&[]);
    let (send_hdr_blk, _) = b.block(&[]);
    let (send_uniform_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let no_pipe = b.compare(Compare::Equal, pipeline_id, zero64);
    branch(&mut b, no_pipe, done_blk, vec![], check_mesh_blk, vec![]);

    b.at(check_mesh_blk);
    let no_mesh = b.compare(Compare::Equal, mesh_id, zero64);
    branch(&mut b, no_mesh, done_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_hdr_blk, vec![], done_blk, vec![]);

    b.at(send_hdr_blk);
    let hdr = frame(&mut b, 24);
    let op = b.int(Bits::B32, u64::from(OP_WIN_DRAW));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, pipeline_id);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, mesh_id);
    let h20 = at_off(&mut b, hdr, 20);
    b.store(h20, uniform_len);
    let twenty_four = b.int(Bits::B64, 24);
    let ok1 = b.call(write_fn, vec![hdr, twenty_four], &[U8])[0];
    branch(&mut b, ok1, send_uniform_blk, vec![], done_blk, vec![]);

    b.at(send_uniform_blk);
    let ulen64 = b.widen(false, uniform_len, Bits::B64);
    let ok2 = b.call(write_fn, vec![uniform_ptr, ulen64], &[U8])[0];
    branch(&mut b, ok2, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8])[0];
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

/// `OP_WIN_UPLOAD_TEXTURE(ptr, width, height, byte_len) -> tex_id: u64` (`0` on fallback/error).
pub(super) fn upload_texture(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [ptr, width, height, byte_len] = b.params(&[ADDR, U32, U32, U64])[..] else {
        unreachable!()
    };
    let (send_hdr_blk, _) = b.block(&[]);
    let (send_data_blk, _) = b.block(&[]);
    let (read_resp_blk, _) = b.block(&[]);
    let (check_blk, _) = b.block(&[]);
    let (ok_blk, _) = b.block(&[]);
    let (fail_blk, _) = b.block(&[]);

    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_hdr_blk, vec![], fail_blk, vec![]);

    b.at(send_hdr_blk);
    let hdr = frame(&mut b, 16);
    let op = b.int(Bits::B32, u64::from(OP_WIN_UPLOAD_TEXTURE));
    let blen32 = b.narrow(byte_len, Bits::B32);
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, width);
    let h8 = at_off(&mut b, hdr, 8);
    b.store(h8, height);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, blen32);
    let sixteen = b.int(Bits::B64, 16);
    let ok1 = b.call(write_fn, vec![hdr, sixteen], &[U8])[0];
    branch(&mut b, ok1, send_data_blk, vec![], fail_blk, vec![]);

    b.at(send_data_blk);
    let ok2 = b.call(write_fn, vec![ptr, byte_len], &[U8])[0];
    branch(&mut b, ok2, read_resp_blk, vec![], fail_blk, vec![]);

    b.at(read_resp_blk);
    let twelve = b.int(Bits::B64, 12);
    let ok3 = b.call(read_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok3, check_blk, vec![], fail_blk, vec![]);

    b.at(check_blk);
    let status = b.load(U32, hdr);
    let one32 = b.int(Bits::B32, 1);
    let is_ok = b.compare(Compare::Equal, status, one32);
    branch(&mut b, is_ok, ok_blk, vec![], fail_blk, vec![]);

    b.at(ok_blk);
    let id_addr = at_off(&mut b, hdr, 4);
    let tex_id = b.load(U64, id_addr);
    b.ret(vec![tex_id]);

    b.at(fail_blk);
    let zero64 = b.int(Bits::B64, 0);
    b.ret(vec![zero64]);

    b.finish(&[U64])
}

/// `OP_WIN_UPDATE_TEXTURE(tex_id, ptr, width, height, byte_len) -> ()`.
pub(super) fn update_texture(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [tex_id, ptr, width, height, byte_len] = b.params(&[U64, ADDR, U32, U32, U64])[..] else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (send_hdr_blk, _) = b.block(&[]);
    let (send_data_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let no_tex = b.compare(Compare::Equal, tex_id, zero64);
    branch(&mut b, no_tex, done_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_hdr_blk, vec![], done_blk, vec![]);

    b.at(send_hdr_blk);
    let hdr = frame(&mut b, 24);
    let op = b.int(Bits::B32, u64::from(OP_WIN_UPDATE_TEXTURE));
    let blen32 = b.narrow(byte_len, Bits::B32);
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, tex_id);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, width);
    let h16 = at_off(&mut b, hdr, 16);
    b.store(h16, height);
    let h20 = at_off(&mut b, hdr, 20);
    b.store(h20, blen32);
    let twenty_four = b.int(Bits::B64, 24);
    let ok1 = b.call(write_fn, vec![hdr, twenty_four], &[U8])[0];
    branch(&mut b, ok1, send_data_blk, vec![], done_blk, vec![]);

    b.at(send_data_blk);
    let ok2 = b.call(write_fn, vec![ptr, byte_len], &[U8])[0];
    branch(&mut b, ok2, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8])[0];
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

/// `OP_WIN_BLIT_BUFFER_TO_TEXTURE(tex_id, buf_handle, host_ptr, width, height, byte_len) -> u8`.
///
/// On Metal, first attempts a zero-copy GPU-to-GPU compute blit into a shared
/// `IOSurface` (`OP_WIN_BLIT_SHARED_SURFACE`, 0 pixel bytes over IPC, 0 CPU
/// readback). Falls back cleanly to `OP_WIN_BLIT_BUFFER_TO_TEXTURE` when
/// running on non-Metal backends or when the host backend does not accept
/// shared surfaces, and returns `0` when headless/offscreen CPU fallback is needed.
pub(super) fn blit_buffer_to_texture(
    enabled_fn: usize,
    write_fn: usize,
    read_fn: usize,
    gpu_download_fn: usize,
    gpu_blit_shared_fn: usize,
) -> Function {
    let mut b = Builder::new();
    let [tex_id, buf_handle, host_ptr, width, height, byte_len] =
        b.params(&[U64, U64, ADDR, U32, U32, U64])[..]
    else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (check_buf_blk, _) = b.block(&[]);
    let (try_shared_blk, _) = b.block(&[]);
    let (send_shared_blk, shared_params) = b.block(&[U64]);
    let [packed_surf] = shared_params[..] else {
        unreachable!()
    };
    let (read_shared_blk, _) = b.block(&[]);
    let (dl_blk, _) = b.block(&[]);
    let (send_hdr_blk, send_params) = b.block(&[ADDR, ADDR, U8]);
    let [src_ptr, alloc_ptr, has_alloc] = send_params[..] else {
        unreachable!()
    };
    let (send_data_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (cleanup_blk, cleanup_params) = b.block(&[U8]);
    let [cleanup_res] = cleanup_params[..] else {
        unreachable!()
    };
    let (free_blk, _) = b.block(&[]);
    let (ret_blk, ret_params) = b.block(&[U8]);
    let [final_res] = ret_params[..] else {
        unreachable!()
    };
    let (done_false_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let zero32 = b.int(Bits::B32, 0);
    let zero8 = b.int(Bits::B8, 0);
    let one8 = b.int(Bits::B8, 1);
    let null_ptr = b.null();

    let no_tex = b.compare(Compare::Equal, tex_id, zero64);
    branch(&mut b, no_tex, done_false_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, check_buf_blk, vec![], done_false_blk, vec![]);

    b.at(check_buf_blk);
    let no_handle = b.compare(Compare::Equal, buf_handle, zero64);
    branch(
        &mut b,
        no_handle,
        send_hdr_blk,
        vec![host_ptr, null_ptr, zero8],
        try_shared_blk,
        vec![],
    );

    b.at(try_shared_blk);
    let packed = b.call(
        gpu_blit_shared_fn,
        vec![tex_id, buf_handle, width, height, byte_len],
        &[U64],
    )[0];
    let has_shared = b.compare(Compare::LessU, zero64, packed);
    branch(
        &mut b,
        has_shared,
        send_shared_blk,
        vec![packed],
        dl_blk,
        vec![],
    );

    b.at(send_shared_blk);
    let shdr = frame(&mut b, 28);
    let sop = b.int(Bits::B32, u64::from(OP_WIN_BLIT_SHARED_SURFACE));
    let shift32 = b.int(Bits::B64, 32);
    let skind64 = b.binary(Binary::ShiftRightU, packed_surf, shift32);
    let skind32 = b.narrow(skind64, Bits::B32);
    let sid32 = b.narrow(packed_surf, Bits::B32);
    b.store(shdr, sop);
    let sh4 = at_off(&mut b, shdr, 4);
    b.store(sh4, tex_id);
    let sh12 = at_off(&mut b, shdr, 12);
    b.store(sh12, width);
    let sh16 = at_off(&mut b, shdr, 16);
    b.store(sh16, height);
    let sh20 = at_off(&mut b, shdr, 20);
    b.store(sh20, skind32);
    let sh24 = at_off(&mut b, shdr, 24);
    b.store(sh24, sid32);
    let twenty_eight = b.int(Bits::B64, 28);
    let ok_sw = b.call(write_fn, vec![shdr, twenty_eight], &[U8])[0];
    branch(&mut b, ok_sw, read_shared_blk, vec![], dl_blk, vec![]);

    b.at(read_shared_blk);
    let four_s = b.int(Bits::B64, 4);
    let ok_sr = b.call(read_fn, vec![shdr, four_s], &[U8])[0];
    let sresp = b.load(U32, shdr);
    let sresp_ok = b.compare(Compare::LessU, zero32, sresp);
    let shared_handled = b.choose(ok_sr, sresp_ok, zero8);
    branch(&mut b, shared_handled, ret_blk, vec![one8], dl_blk, vec![]);

    b.at(dl_blk);
    let (tmp_ptr, _tmp_cap) = b.owned_alloc(byte_len);
    let ok_dl = b.call(
        gpu_download_fn,
        vec![buf_handle, tmp_ptr, byte_len, zero8],
        &[U8],
    )[0];
    let chosen_ptr = b.choose(ok_dl, tmp_ptr, host_ptr);
    b.jump(send_hdr_blk, vec![chosen_ptr, tmp_ptr, one8]);

    b.at(send_hdr_blk);
    let hdr = frame(&mut b, 24);
    let op = b.int(Bits::B32, u64::from(OP_WIN_BLIT_BUFFER_TO_TEXTURE));
    let blen32 = b.narrow(byte_len, Bits::B32);
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, tex_id);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, width);
    let h16 = at_off(&mut b, hdr, 16);
    b.store(h16, height);
    let h20 = at_off(&mut b, hdr, 20);
    b.store(h20, blen32);
    let twenty_four = b.int(Bits::B64, 24);
    let ok1 = b.call(write_fn, vec![hdr, twenty_four], &[U8])[0];
    branch(&mut b, ok1, send_data_blk, vec![], cleanup_blk, vec![zero8]);

    b.at(send_data_blk);
    let ok2 = b.call(write_fn, vec![src_ptr, byte_len], &[U8])[0];
    branch(&mut b, ok2, read_blk, vec![], cleanup_blk, vec![zero8]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let ok3 = b.call(read_fn, vec![hdr, four], &[U8])[0];
    let resp = b.load(U32, hdr);
    let resp_ok = b.compare(Compare::LessU, zero32, resp);
    let ok_final = b.choose(ok3, resp_ok, zero8);
    b.jump(cleanup_blk, vec![ok_final]);

    b.at(cleanup_blk);
    branch(
        &mut b,
        has_alloc,
        free_blk,
        vec![],
        ret_blk,
        vec![cleanup_res],
    );

    b.at(free_blk);
    b.owned_free(alloc_ptr);
    b.jump(ret_blk, vec![cleanup_res]);

    b.at(ret_blk);
    b.ret(vec![final_res]);

    b.at(done_false_blk);
    b.ret(vec![zero8]);

    b.finish(&[U8])
}

/// `OP_WIN_FREE_MESH(mesh_id: u64) -> ()`.
pub(super) fn free_mesh(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [mesh_id] = b.params(&[U64])[..] else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let no_mesh = b.compare(Compare::Equal, mesh_id, zero64);
    branch(&mut b, no_mesh, done_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], done_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 12);
    let op = b.int(Bits::B32, u64::from(OP_WIN_FREE_MESH));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, mesh_id);
    let twelve = b.int(Bits::B64, 12);
    let ok = b.call(write_fn, vec![hdr, twelve], &[U8])[0];
    branch(&mut b, ok, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8])[0];
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}

/// `OP_WIN_DRAW_TEXTURE(tex_id, min_x, min_y, max_x, max_y) -> ()`.
pub(super) fn draw_texture(enabled_fn: usize, write_fn: usize, read_fn: usize) -> Function {
    let mut b = Builder::new();
    let [tex_id, min_x, min_y, max_x, max_y] = b.params(&[U64, F32, F32, F32, F32])[..] else {
        unreachable!()
    };
    let (check_en_blk, _) = b.block(&[]);
    let (send_blk, _) = b.block(&[]);
    let (read_blk, _) = b.block(&[]);
    let (done_blk, _) = b.block(&[]);

    let zero64 = b.int(Bits::B64, 0);
    let no_tex = b.compare(Compare::Equal, tex_id, zero64);
    branch(&mut b, no_tex, done_blk, vec![], check_en_blk, vec![]);

    b.at(check_en_blk);
    let en = b.call(enabled_fn, vec![], &[U8])[0];
    branch(&mut b, en, send_blk, vec![], done_blk, vec![]);

    b.at(send_blk);
    let hdr = frame(&mut b, 32);
    let op = b.int(Bits::B32, u64::from(OP_WIN_DRAW_TEXTURE));
    b.store(hdr, op);
    let h4 = at_off(&mut b, hdr, 4);
    b.store(h4, tex_id);
    let h12 = at_off(&mut b, hdr, 12);
    b.store(h12, min_x);
    let h16 = at_off(&mut b, hdr, 16);
    b.store(h16, min_y);
    let h20 = at_off(&mut b, hdr, 20);
    b.store(h20, max_x);
    let h24 = at_off(&mut b, hdr, 24);
    b.store(h24, max_y);
    let twenty_eight = b.int(Bits::B64, 28);
    let ok1 = b.call(write_fn, vec![hdr, twenty_eight], &[U8])[0];
    branch(&mut b, ok1, read_blk, vec![], done_blk, vec![]);

    b.at(read_blk);
    let four = b.int(Bits::B64, 4);
    let _ = b.call(read_fn, vec![hdr, four], &[U8])[0];
    b.jump(done_blk, vec![]);

    b.at(done_blk);
    b.ret(vec![]);

    b.finish(&[])
}
