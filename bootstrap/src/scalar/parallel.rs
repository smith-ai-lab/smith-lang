//! Multithreaded parallel-for runtime (`<parallel_for>`) and cache-tiled `f32`
//! GEMM row-slice kernels (`<gemm_f32_rows>`, scalar for portable targets and
//! 4×8 register-blocked SIMD micro-kernel for x86-64 SSE and arm64 NEON).

use super::{
    Binary, Bits, Builder, Compare, Constant, FloatBinary, FloatBits, Function, Fused, Lane, Op,
    Raw, System, Type, Value,
};

const ADDR: Type = Type::Address;
const U64: Type = Type::Int(Bits::B64);
const F32: Type = Type::Float(FloatBits::F32);
const F64: Type = Type::Float(FloatBits::F64);
const V4F32: Type = Type::Vector(Lane::Float(FloatBits::F32));
const V2F64: Type = Type::Vector(Lane::Float(FloatBits::F64));

const MAX_THREADS: u64 = 64;
const POOL_STATE_BYTES: u64 = 8192;
const MAIN_SPIN_ITERS: u64 = 32768;
const GEMM_NC: u64 = 64;
const GEMM_KC: u64 = 64;

fn at_off(b: &mut Builder, base: Value, off: u64) -> Value {
    if off == 0 {
        base
    } else {
        let o = b.int(Bits::B64, off);
        b.binary(Binary::Add, base, o)
    }
}

fn load_off(b: &mut Builder, ty: Type, base: Value, off: u64) -> Value {
    let a = at_off(b, base, off);
    b.load(ty, a)
}

fn store_off(b: &mut Builder, base: Value, off: u64, val: Value) {
    let a = at_off(b, base, off);
    b.store(a, val);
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

fn min_u64(b: &mut Builder, a: Value, bv: Value) -> Value {
    let lt = b.compare(Compare::LessU, a, bv);
    b.choose(lt, a, bv)
}

/// `<parallel_for>(worker_addr: Address, total: u64, ctx: Address, max_threads: u64) -> ()`
///
/// Short-circuits synchronously without querying CPU count or touching the pool
/// when `total < 2` or `max_threads < 2`. Otherwise lazily initializes a
/// process-wide persistent worker thread pool (spawning up to `min(cpus - 1, 63)`
/// detached daemon threads once), acquires the non-blocking `busy` CAS lock
/// (falling back synchronously on nested/re-entrant calls so they never
/// deadlock), dispatches disjoint chunks via per-worker generation counters with
/// hybrid spin + OS futex/ulock parking, runs chunk 0 on the calling thread, and
/// waits for completion before releasing the pool lock.
///
/// Pool state layout (8192-byte zero-initialized page):
/// - `+0`:   `busy: AtomicU32` (0 = free, 1 = active caller)
/// - `+8`:   `num_workers: u64` (0..=63)
/// - `+64`:  `worker_addr: Address`
/// - `+72`:  `ctx: Address`
/// - `+80`:  `total: u64`
/// - `+88`:  `chunk: u64`
/// - `+128`: `remaining: AtomicU32`
/// - `+132`: `main_sleeping: AtomicU32`
/// - `+128 + t * 64` (for worker `t` in `1..=63`):
///   - `+0`:  `gen: AtomicU32`
///   - `+4`:  `sleeping: AtomicU32`
///   - `+8`:  `pool_ptr: u64`
///   - `+16`: `tid: u64`
pub(super) fn parallel_for() -> Function {
    let mut b = Builder::new();
    let p = b.params(&[ADDR, U64, ADDR, U64]);
    let (worker_addr, total, ctx, max_threads) = (p[0], p[1], p[2], p[3]);

    let zero64 = b.int(Bits::B64, 0);
    let one64 = b.int(Bits::B64, 1);
    let two64 = b.int(Bits::B64, 2);
    let max_t = b.int(Bits::B64, MAX_THREADS);
    let sixty_four64 = b.int(Bits::B64, 64);
    let one_twenty_eight64 = b.int(Bits::B64, 128);
    let spin_limit = b.int(Bits::B64, MAIN_SPIN_ITERS);
    let ptr_tmp = b.emit(Op::Frame { bytes: 8 }, &[ADDR])[0];

    let (empty_ret, _) = b.block(&[]);
    let (check_limit, _) = b.block(&[]);
    let (check_pool, _) = b.block(&[]);
    let (init_pool, _) = b.block(&[]);
    let (init_alloc_ok, _) = b.block(&[]);
    let (sp_head, sp_p) = b.block(&[U64, U64]); // (t, spawned)
    let (sp_body, _) = b.block(&[]);
    let (sp_done, sp_done_p) = b.block(&[U64]); // (spawned)
    let (try_lock, try_lock_p) = b.block(&[U64]); // (pool_u64)
    let (dispatch, disp_p) = b.block(&[ADDR]); // (pool_addr)
    let (dispatch_work, _) = b.block(&[]);
    let (wake_head, wake_p) = b.block(&[U64]); // (t)
    let (wake_body, _) = b.block(&[]);
    let (wake_syscall, _) = b.block(&[]);
    let (wake_next, _) = b.block(&[]);
    let (run_main, _) = b.block(&[]);
    let (spin_head, spin_p) = b.block(&[U64]); // (spin_iter)
    let (spin_step, _) = b.block(&[]);
    let (park_enter, _) = b.block(&[]);
    let (park_loop, _) = b.block(&[]);
    let (park_wait, park_wait_p) = b.block(&[U64]); // (r)
    let (park_clear, _) = b.block(&[]);
    let (unlock_done, _) = b.block(&[]);
    let (unlock_single, _) = b.block(&[]);
    let (single_blk, _) = b.block(&[]);

    let is_zero = b.compare(Compare::Equal, total, zero64);
    branch(&mut b, is_zero, empty_ret, vec![], check_limit, vec![]);

    b.at(empty_ret);
    b.ret(vec![]);

    // Short-circuit synchronously before querying pool state or CPU count.
    b.at(check_limit);
    let total_or_max = min_u64(&mut b, total, max_threads);
    let limit = min_u64(&mut b, total_or_max, max_t);
    let limit_single = b.compare(Compare::LessU, limit, two64);
    branch(&mut b, limit_single, single_blk, vec![], check_pool, vec![]);

    // Check process-wide static pool slot (0 or <0 on single-threaded targets).
    b.at(check_pool);
    let pool_slot_u64 = raw(&mut b, Raw::PoolState, vec![]);
    let has_slot = b.compare(Compare::LessS, zero64, pool_slot_u64);
    let (load_slot, _) = b.block(&[]);
    branch(&mut b, has_slot, load_slot, vec![], single_blk, vec![]);

    b.at(load_slot);
    let pool_u64 = raw(&mut b, Raw::AtomicLoad64, vec![pool_slot_u64]);
    let pool_uninit = b.compare(Compare::Equal, pool_u64, zero64);
    branch(
        &mut b,
        pool_uninit,
        init_pool,
        vec![],
        try_lock,
        vec![pool_u64],
    );

    // Cold path: initialize the persistent pool once per process.
    b.at(init_pool);
    let raw_cpus = raw(&mut b, Raw::CpuCount, vec![]);
    let lt_two = b.compare(Compare::LessS, raw_cpus, two64);
    let (alloc_pool_blk, _) = b.block(&[]);
    branch(&mut b, lt_two, single_blk, vec![], alloc_pool_blk, vec![]);

    b.at(alloc_pool_blk);
    let cpus = min_u64(&mut b, raw_cpus, max_t);
    let target_workers = b.binary(Binary::Sub, cpus, one64);
    let pool_bytes = b.int(Bits::B64, POOL_STATE_BYTES);
    let new_pool_u64 = raw(&mut b, Raw::ThreadAlloc, vec![pool_bytes]);
    let alloc_ok = b.compare(Compare::LessS, zero64, new_pool_u64);
    branch(&mut b, alloc_ok, init_alloc_ok, vec![], single_blk, vec![]);

    b.at(init_alloc_ok);
    b.store(ptr_tmp, new_pool_u64);
    let init_pool_addr = b.load(ADDR, ptr_tmp);
    // Hold busy = 1 during initialization and the first dispatch.
    let _ = raw(&mut b, Raw::AtomicStore32, vec![init_pool_addr, one64]);
    b.jump(sp_head, vec![one64, zero64]);

    b.at(sp_head);
    let (sp_t, sp_count) = (sp_p[0], sp_p[1]);
    let sp_more = b.compare(Compare::LessU, sp_count, target_workers);
    branch(&mut b, sp_more, sp_body, vec![], sp_done, vec![sp_count]);

    b.at(sp_body);
    let sp_off = b.binary(Binary::Mul, sp_t, sixty_four64);
    let sp_off2 = b.binary(Binary::Add, sp_off, one_twenty_eight64);
    let sp_slot = b.binary(Binary::Add, init_pool_addr, sp_off2);
    store_off(&mut b, sp_slot, 8, new_pool_u64); // pool_ptr
    store_off(&mut b, sp_slot, 16, sp_t); // tid (1..=63)
    let tid_res = raw(&mut b, Raw::ThreadSpawn, vec![sp_slot]);
    let sp_ok = b.compare(Compare::LessS, zero64, tid_res);
    let sp_t_next = b.binary(Binary::Add, sp_t, one64);
    let sp_c_next = b.binary(Binary::Add, sp_count, one64);
    branch(
        &mut b,
        sp_ok,
        sp_head,
        vec![sp_t_next, sp_c_next],
        sp_done,
        vec![sp_count],
    );

    b.at(sp_done);
    let spawned_workers = sp_done_p[0];
    store_off(&mut b, init_pool_addr, 8, spawned_workers);
    let _ = raw(
        &mut b,
        Raw::AtomicStore64,
        vec![pool_slot_u64, new_pool_u64],
    );
    b.jump(dispatch, vec![init_pool_addr]);

    // Warm path: acquire pool.busy via CAS(0 -> 1); fall back synchronously if busy.
    b.at(try_lock);
    b.store(ptr_tmp, try_lock_p[0]);
    let warm_pool_addr = b.load(ADDR, ptr_tmp);
    let prev_busy = raw(
        &mut b,
        Raw::AtomicCas32,
        vec![warm_pool_addr, zero64, one64],
    );
    let got_lock = b.compare(Compare::Equal, prev_busy, zero64);
    branch(
        &mut b,
        got_lock,
        dispatch,
        vec![warm_pool_addr],
        single_blk,
        vec![],
    );

    // Dispatch work while holding pool.busy == 1.
    b.at(dispatch);
    let pool_addr = disp_p[0];
    let num_workers = load_off(&mut b, U64, pool_addr, 8);
    let avail_threads = b.binary(Binary::Add, num_workers, one64);
    let threads = min_u64(&mut b, avail_threads, limit);
    let is_single = b.compare(Compare::LessU, threads, two64);
    branch(
        &mut b,
        is_single,
        unlock_single,
        vec![],
        dispatch_work,
        vec![],
    );

    b.at(dispatch_work);
    let t_minus_1 = b.binary(Binary::Sub, threads, one64);
    let num = b.binary(Binary::Add, total, t_minus_1);
    let raw_chunk = b.binary(Binary::DivU, num, threads);
    let thirty_two64 = b.int(Bits::B64, 32);
    let fifteen64 = b.int(Bits::B64, 15);
    let mask16 = b.int(Bits::B64, !15u64);
    let raw_plus15 = b.binary(Binary::Add, raw_chunk, fifteen64);
    let aligned_chunk = b.binary(Binary::And, raw_plus15, mask16);
    let lt32 = b.compare(Compare::LessU, raw_chunk, thirty_two64);
    let chunk = b.choose(lt32, raw_chunk, aligned_chunk);

    let chunk_m1 = b.binary(Binary::Sub, chunk, one64);
    let total_p_cm1 = b.binary(Binary::Add, total, chunk_m1);
    let needed_threads = b.binary(Binary::DivU, total_p_cm1, chunk);
    let actual_threads = min_u64(&mut b, threads, needed_threads);
    let actual_single = b.compare(Compare::LessU, actual_threads, two64);
    let (publish_job, _) = b.block(&[]);
    branch(
        &mut b,
        actual_single,
        unlock_single,
        vec![],
        publish_job,
        vec![],
    );

    b.at(publish_job);
    let active_workers = b.binary(Binary::Sub, actual_threads, one64);
    store_off(&mut b, pool_addr, 64, worker_addr);
    store_off(&mut b, pool_addr, 72, ctx);
    store_off(&mut b, pool_addr, 80, total);
    store_off(&mut b, pool_addr, 88, chunk);
    let rem_addr = at_off(&mut b, pool_addr, 128);
    let ms_addr = at_off(&mut b, pool_addr, 132);
    let _ = raw(&mut b, Raw::AtomicStore32, vec![rem_addr, active_workers]);
    b.jump(wake_head, vec![one64]);

    // Wake workers t = 1..=active_workers via per-worker generation counter.
    b.at(wake_head);
    let wt = wake_p[0];
    let wt_more = b.compare(Compare::LessU, wt, actual_threads);
    branch(&mut b, wt_more, wake_body, vec![], run_main, vec![]);

    b.at(wake_body);
    let w_off = b.binary(Binary::Mul, wt, sixty_four64);
    let w_off2 = b.binary(Binary::Add, w_off, one_twenty_eight64);
    let w_slot = b.binary(Binary::Add, pool_addr, w_off2);
    let _ = raw(&mut b, Raw::AtomicAdd32, vec![w_slot, one64]);
    let w_sleep = at_off(&mut b, w_slot, 4);
    let asleep = raw(&mut b, Raw::AtomicLoad32, vec![w_sleep]);
    let need_wake = b.compare(Compare::LessU, zero64, asleep);
    branch(&mut b, need_wake, wake_syscall, vec![], wake_next, vec![]);

    b.at(wake_syscall);
    let _ = raw(&mut b, Raw::FutexWake, vec![w_slot, one64]);
    b.jump(wake_next, vec![]);

    b.at(wake_next);
    let wt_next = b.binary(Binary::Add, wt, one64);
    b.jump(wake_head, vec![wt_next]);

    // Execute chunk 0 on the calling thread: [0, min(chunk, total)).
    b.at(run_main);
    let e0 = min_u64(&mut b, chunk, total);
    let _ = raw(&mut b, Raw::ThreadCall, vec![worker_addr, zero64, e0, ctx]);
    b.jump(spin_head, vec![zero64]);

    // Hybrid spin-wait followed by OS futex/ulock wait until pool.remaining == 0.
    b.at(spin_head);
    let sp_iter = spin_p[0];
    let rem_now = raw(&mut b, Raw::AtomicLoad32, vec![rem_addr]);
    let rem_zero = b.compare(Compare::Equal, rem_now, zero64);
    let (check_spin, _) = b.block(&[]);
    branch(&mut b, rem_zero, unlock_done, vec![], check_spin, vec![]);

    b.at(check_spin);
    let keep_spin = b.compare(Compare::LessU, sp_iter, spin_limit);
    branch(&mut b, keep_spin, spin_step, vec![], park_enter, vec![]);

    b.at(spin_step);
    let _ = raw(&mut b, Raw::CpuPause, vec![]);
    let sp_next = b.binary(Binary::Add, sp_iter, one64);
    b.jump(spin_head, vec![sp_next]);

    b.at(park_enter);
    let _ = raw(&mut b, Raw::AtomicStore32, vec![ms_addr, one64]);
    b.jump(park_loop, vec![]);

    b.at(park_loop);
    let rem_park = raw(&mut b, Raw::AtomicLoad32, vec![rem_addr]);
    let rem_park_zero = b.compare(Compare::Equal, rem_park, zero64);
    branch(
        &mut b,
        rem_park_zero,
        park_clear,
        vec![],
        park_wait,
        vec![rem_park],
    );

    b.at(park_wait);
    let _ = raw(&mut b, Raw::FutexWait, vec![rem_addr, park_wait_p[0]]);
    b.jump(park_loop, vec![]);

    b.at(park_clear);
    let _ = raw(&mut b, Raw::AtomicStore32, vec![ms_addr, zero64]);
    b.jump(unlock_done, vec![]);

    b.at(unlock_done);
    let _ = raw(&mut b, Raw::AtomicStore32, vec![pool_addr, zero64]);
    b.ret(vec![]);

    b.at(unlock_single);
    let _ = raw(&mut b, Raw::AtomicStore32, vec![pool_addr, zero64]);
    b.jump(single_blk, vec![]);

    // Single-threaded fast path (also used for re-entrant fallback).
    b.at(single_blk);
    let _ = raw(
        &mut b,
        Raw::ThreadCall,
        vec![worker_addr, zero64, total, ctx],
    );
    b.ret(vec![]);

    let mut f = b.finish(&[]);
    f.name = "<parallel_for>".to_string();
    f
}

/// Portable scalar cache-tiled (`NC = 64`, `KC = 64`) `f32` GEMM row-slice
/// kernel:
/// `<gemm_f32_rows>(start: u64, end: u64, ctx: Address) -> ()`
///
/// `ctx` layout (64 bytes):
/// - `+0`:  `c_ptr: Address`
/// - `+8`:  `a_ptr: Address`
/// - `+16`: `b_ptr: Address`
/// - `+24`: `m: u64`
/// - `+32`: `n: u64`
/// - `+40`: `k: u64`
/// - `+48`: `a_trans: u64` (0 = A[i, k], 1 = A[k, i])
/// - `+56`: `b_trans: u64` (0 = B[k, j], 1 = B[j, k])
pub(super) fn gemm_f32_rows() -> Function {
    gemm_rows_scalar(FloatBits::F32)
}

/// Portable scalar cache-tiled (`NC = 64`, `KC = 64`) `f64` GEMM row-slice
/// kernel:
/// `<gemm_f64_rows>(start: u64, end: u64, ctx: Address) -> ()`
pub(super) fn gemm_f64_rows() -> Function {
    gemm_rows_scalar(FloatBits::F64)
}

fn gemm_rows_scalar(fbits: FloatBits) -> Function {
    let mut b = Builder::new();
    let p = b.params(&[U64, U64, ADDR]);
    let (start, end, ctx) = (p[0], p[1], p[2]);

    let fty = match fbits {
        FloatBits::F32 => F32,
        FloatBits::F64 => F64,
    };
    let elem_bytes: u64 = match fbits {
        FloatBits::F32 => 4,
        FloatBits::F64 => 8,
    };

    let c_ptr = load_off(&mut b, ADDR, ctx, 0);
    let a_ptr = load_off(&mut b, ADDR, ctx, 8);
    let b_ptr = load_off(&mut b, ADDR, ctx, 16);
    let m = load_off(&mut b, U64, ctx, 24);
    let n = load_off(&mut b, U64, ctx, 32);
    let k = load_off(&mut b, U64, ctx, 40);
    let a_trans = load_off(&mut b, U64, ctx, 48);
    let b_trans = load_off(&mut b, U64, ctx, 56);

    let zero64 = b.int(Bits::B64, 0);
    let one64 = b.int(Bits::B64, 1);
    let elem64 = b.int(Bits::B64, elem_bytes);
    let nc64 = b.int(Bits::B64, GEMM_NC);
    let kc64 = b.int(Bits::B64, GEMM_KC);
    let zero_f = match fbits {
        FloatBits::F32 => b.float(FloatBits::F32, 0.0f32.to_bits() as u64),
        FloatBits::F64 => b.float(FloatBits::F64, 0.0f64.to_bits()),
    };

    let row_bytes = b.binary(Binary::Mul, n, elem64);
    let k_bytes = b.binary(Binary::Mul, k, elem64);
    let m_bytes = b.binary(Binary::Mul, m, elem64);

    let is_a_trans = b.compare(Compare::LessU, zero64, a_trans);
    let a_row_stride = b.choose(is_a_trans, elem64, k_bytes);
    let a_k_stride = b.choose(is_a_trans, m_bytes, elem64);

    let is_b_trans = b.compare(Compare::LessU, zero64, b_trans);
    let b_k_stride = b.choose(is_b_trans, elem64, row_bytes);
    let b_j_stride = b.choose(is_b_trans, k_bytes, elem64);

    // 1. Zero-initialize C[start..end, 0..n].
    let (zi_head, zi_p) = b.block(&[U64]);
    let (zi_body, _) = b.block(&[]);
    let (zj_head, zj_p) = b.block(&[U64]);
    let (zj_body, _) = b.block(&[]);
    let (zi_next, _) = b.block(&[]);
    let (tiles_start, _) = b.block(&[]);
    b.jump(zi_head, vec![start]);

    b.at(zi_head);
    let zi = zi_p[0];
    let zi_cond = b.compare(Compare::LessU, zi, end);
    branch(&mut b, zi_cond, zi_body, vec![], tiles_start, vec![]);

    b.at(zi_body);
    let zc_off = b.binary(Binary::Mul, zi, row_bytes);
    let zc_row = b.binary(Binary::Add, c_ptr, zc_off);
    b.jump(zj_head, vec![zero64]);

    b.at(zj_head);
    let zj = zj_p[0];
    let zj_cond = b.compare(Compare::LessU, zj, n);
    branch(&mut b, zj_cond, zj_body, vec![], zi_next, vec![]);

    b.at(zj_body);
    let zj_off = b.binary(Binary::Mul, zj, elem64);
    let z_addr = b.binary(Binary::Add, zc_row, zj_off);
    b.store(z_addr, zero_f);
    let zj_n = b.binary(Binary::Add, zj, one64);
    b.jump(zj_head, vec![zj_n]);

    b.at(zi_next);
    let zi_n = b.binary(Binary::Add, zi, one64);
    b.jump(zi_head, vec![zi_n]);

    // 2. Cache-tiled loops: jc -> kc -> i -> kk -> j
    b.at(tiles_start);
    let (jc_head, jc_p) = b.block(&[U64]);
    let (jc_body, _) = b.block(&[]);
    let (kc_head, kc_p) = b.block(&[U64]);
    let (kc_body, _) = b.block(&[]);
    let (i_head, i_p) = b.block(&[U64]);
    let (i_body, _) = b.block(&[]);
    let (kk_head, kk_p) = b.block(&[U64]);
    let (kk_body, _) = b.block(&[]);
    let (j_head, j_p) = b.block(&[U64]);
    let (j_body, _) = b.block(&[]);
    let (kk_next_blk, _) = b.block(&[]);
    let (i_next_blk, _) = b.block(&[]);
    let (kc_next_blk, _) = b.block(&[]);
    let (jc_next_blk, _) = b.block(&[]);
    let (done, _) = b.block(&[]);
    b.jump(jc_head, vec![zero64]);

    b.at(jc_head);
    let jc = jc_p[0];
    let jc_cond = b.compare(Compare::LessU, jc, n);
    branch(&mut b, jc_cond, jc_body, vec![], done, vec![]);

    b.at(jc_body);
    let jc_plus = b.binary(Binary::Add, jc, nc64);
    let j_end = min_u64(&mut b, jc_plus, n);
    b.jump(kc_head, vec![zero64]);

    b.at(kc_head);
    let kc = kc_p[0];
    let kc_cond = b.compare(Compare::LessU, kc, k);
    branch(&mut b, kc_cond, kc_body, vec![], jc_next_blk, vec![]);

    b.at(kc_body);
    let kc_plus = b.binary(Binary::Add, kc, kc64);
    let k_end = min_u64(&mut b, kc_plus, k);
    b.jump(i_head, vec![start]);

    b.at(i_head);
    let iv = i_p[0];
    let i_cond = b.compare(Compare::LessU, iv, end);
    branch(&mut b, i_cond, i_body, vec![], kc_next_blk, vec![]);

    b.at(i_body);
    let c_row_off = b.binary(Binary::Mul, iv, row_bytes);
    let c_row = b.binary(Binary::Add, c_ptr, c_row_off);
    let a_i_off = b.binary(Binary::Mul, iv, a_row_stride);
    let a_row = b.binary(Binary::Add, a_ptr, a_i_off);
    b.jump(kk_head, vec![kc]);

    b.at(kk_head);
    let kk = kk_p[0];
    let kk_cond = b.compare(Compare::LessU, kk, k_end);
    branch(&mut b, kk_cond, kk_body, vec![], i_next_blk, vec![]);

    b.at(kk_body);
    let a_k_off = b.binary(Binary::Mul, kk, a_k_stride);
    let a_addr = b.binary(Binary::Add, a_row, a_k_off);
    let a_ik = b.load(fty, a_addr);
    let b_k_off = b.binary(Binary::Mul, kk, b_k_stride);
    let b_row = b.binary(Binary::Add, b_ptr, b_k_off);
    b.jump(j_head, vec![jc]);

    b.at(j_head);
    let jv = j_p[0];
    let j_cond = b.compare(Compare::LessU, jv, j_end);
    branch(&mut b, j_cond, j_body, vec![], kk_next_blk, vec![]);

    b.at(j_body);
    let c_j_off = b.binary(Binary::Mul, jv, elem64);
    let b_j_off = b.binary(Binary::Mul, jv, b_j_stride);
    let b_addr = b.binary(Binary::Add, b_row, b_j_off);
    let c_addr = b.binary(Binary::Add, c_row, c_j_off);
    let b_kj = b.load(fty, b_addr);
    let c_ij = b.load(fty, c_addr);
    let prod = b.float_binary(FloatBinary::Mul, a_ik, b_kj);
    let sum = b.float_binary(FloatBinary::Add, c_ij, prod);
    b.store(c_addr, sum);
    let j_n = b.binary(Binary::Add, jv, one64);
    b.jump(j_head, vec![j_n]);

    b.at(kk_next_blk);
    let kk_n = b.binary(Binary::Add, kk, one64);
    b.jump(kk_head, vec![kk_n]);

    b.at(i_next_blk);
    let i_n = b.binary(Binary::Add, iv, one64);
    b.jump(i_head, vec![i_n]);

    b.at(kc_next_blk);
    let kc_n = b.binary(Binary::Add, kc, kc64);
    b.jump(kc_head, vec![kc_n]);

    b.at(jc_next_blk);
    let jc_n = b.binary(Binary::Add, jc, nc64);
    b.jump(jc_head, vec![jc_n]);

    b.at(done);
    b.ret(vec![]);

    let mut f = b.finish(&[]);
    f.name = match fbits {
        FloatBits::F32 => "<gemm_f32_rows>",
        FloatBits::F64 => "<gemm_f64_rows>",
    }
    .to_string();
    f
}

/// Cache-tiled (`NC = 64`, `KC = 64`) 4×(2*lanes) register-blocked SIMD FMA
/// micro-kernel for `<gemm_f32_rows>` (4×8 `v4f32`) used by `scalar::unroll`.
/// Native x86-64 and arm64 backends emit dedicated AVX2/NEON FMA microkernels
/// directly in machine code.
pub(crate) fn build_gemm_f32_rows_simd() -> Function {
    build_gemm_rows_simd(FloatBits::F32)
}

/// Cache-tiled (`NC = 64`, `KC = 64`) 4×4 register-blocked SIMD FMA
/// micro-kernel for `<gemm_f64_rows>` (`v2f64`) used by `scalar::unroll`.
pub(crate) fn build_gemm_f64_rows_simd() -> Function {
    build_gemm_rows_simd(FloatBits::F64)
}

fn build_gemm_rows_simd(fbits: FloatBits) -> Function {
    let mut b = Builder::new();
    let p = b.params(&[U64, U64, ADDR]);
    let (start, end, ctx) = (p[0], p[1], p[2]);

    let (fty, vty, elem_bytes, lanes) = match fbits {
        FloatBits::F32 => (F32, V4F32, 4u64, 4u64),
        FloatBits::F64 => (F64, V2F64, 8u64, 2u64),
    };
    let two_lanes = lanes * 2;

    let c_ptr = load_off(&mut b, ADDR, ctx, 0);
    let a_ptr = load_off(&mut b, ADDR, ctx, 8);
    let b_ptr = load_off(&mut b, ADDR, ctx, 16);
    let m = load_off(&mut b, U64, ctx, 24);
    let n = load_off(&mut b, U64, ctx, 32);
    let k = load_off(&mut b, U64, ctx, 40);
    let a_trans = load_off(&mut b, U64, ctx, 48);
    let b_trans = load_off(&mut b, U64, ctx, 56);

    let zero64 = b.int(Bits::B64, 0);
    let one64 = b.int(Bits::B64, 1);
    let four64 = b.int(Bits::B64, 4);
    let elem64 = b.int(Bits::B64, elem_bytes);
    let lanes64 = b.int(Bits::B64, lanes);
    let two_lanes64 = b.int(Bits::B64, two_lanes);
    let sixteen64 = b.int(Bits::B64, 16);
    let nc64 = b.int(Bits::B64, GEMM_NC);
    let kc64 = b.int(Bits::B64, GEMM_KC);
    let zero_f = match fbits {
        FloatBits::F32 => b.float(FloatBits::F32, 0.0f32.to_bits() as u64),
        FloatBits::F64 => b.float(FloatBits::F64, 0.0f64.to_bits()),
    };
    let zero_v = b.emit(Op::Constant(Constant::Vector(0, 0)), &[vty])[0];

    let row_bytes = b.binary(Binary::Mul, n, elem64);
    let row_bytes_2 = b.binary(Binary::Add, row_bytes, row_bytes);
    let row_bytes_3 = b.binary(Binary::Add, row_bytes_2, row_bytes);

    let is_trans = b.compare(Compare::LessU, zero64, a_trans);
    let k_bytes = b.binary(Binary::Mul, k, elem64);
    let m_bytes = b.binary(Binary::Mul, m, elem64);
    let a_row_stride = b.choose(is_trans, elem64, k_bytes);
    let a_row_stride_2 = b.binary(Binary::Add, a_row_stride, a_row_stride);
    let a_row_stride_3 = b.binary(Binary::Add, a_row_stride_2, a_row_stride);
    let a_k_stride = b.choose(is_trans, m_bytes, elem64);
    let is_b_trans = b.compare(Compare::LessU, zero64, b_trans);

    // 1. SIMD zero-initialize C[start..end, 0..n].
    let (zi_head, zi_p) = b.block(&[U64]);
    let (zi_body, _) = b.block(&[]);
    let (zj_vec_head, zj_vec_p) = b.block(&[U64]);
    let (zj_vec_body, _) = b.block(&[]);
    let (zj_rem_head, zj_rem_p) = b.block(&[U64]);
    let (zj_rem_body, _) = b.block(&[]);
    let (zi_next, _) = b.block(&[]);
    let (dispatch_b, _) = b.block(&[]);
    let (tiles_start, _) = b.block(&[]);
    let (bt_start, _) = b.block(&[]);
    b.jump(zi_head, vec![start]);

    b.at(zi_head);
    let zi = zi_p[0];
    let zi_cond = b.compare(Compare::LessU, zi, end);
    branch(&mut b, zi_cond, zi_body, vec![], dispatch_b, vec![]);

    b.at(zi_body);
    let zc_off = b.binary(Binary::Mul, zi, row_bytes);
    let zc_row = b.binary(Binary::Add, c_ptr, zc_off);
    b.jump(zj_vec_head, vec![zero64]);

    b.at(zj_vec_head);
    let zj = zj_vec_p[0];
    let zj_plus_v = b.binary(Binary::Add, zj, lanes64);
    let zj_no_vec = b.compare(Compare::LessU, n, zj_plus_v);
    branch(
        &mut b,
        zj_no_vec,
        zj_rem_head,
        vec![zj],
        zj_vec_body,
        vec![],
    );

    b.at(zj_vec_body);
    let zj_off = b.binary(Binary::Mul, zj, elem64);
    let z_addr = b.binary(Binary::Add, zc_row, zj_off);
    b.store(z_addr, zero_v);
    b.jump(zj_vec_head, vec![zj_plus_v]);

    b.at(zj_rem_head);
    let zjr = zj_rem_p[0];
    let zjr_cond = b.compare(Compare::LessU, zjr, n);
    branch(&mut b, zjr_cond, zj_rem_body, vec![], zi_next, vec![]);

    b.at(zj_rem_body);
    let zjr_off = b.binary(Binary::Mul, zjr, elem64);
    let zjr_addr = b.binary(Binary::Add, zc_row, zjr_off);
    b.store(zjr_addr, zero_f);
    let zjr_n = b.binary(Binary::Add, zjr, one64);
    b.jump(zj_rem_head, vec![zjr_n]);

    b.at(zi_next);
    let zi_n = b.binary(Binary::Add, zi, one64);
    b.jump(zi_head, vec![zi_n]);

    // Dispatch b_trans != 0 to strided B-transposed loop (native backends pack B).
    b.at(dispatch_b);
    branch(&mut b, is_b_trans, bt_start, vec![], tiles_start, vec![]);

    // 2a. Cache-tiled SIMD FMA loops for B[k, j] (b_trans == 0)
    b.at(tiles_start);
    let (jc_head, jc_p) = b.block(&[U64]);
    let (jc_body, _) = b.block(&[]);
    let (kc_head, kc_p) = b.block(&[U64]);
    let (kc_body, _) = b.block(&[]);
    let (i4_head, i4_p) = b.block(&[U64]);
    let (i4_body, _) = b.block(&[]);
    let (j8_head, j8_p) = b.block(&[U64]);
    let (j8_body, _) = b.block(&[]);
    let (k48_head, k48_p) = b.block(&[
        U64, ADDR, ADDR, ADDR, ADDR, ADDR, vty, vty, vty, vty, vty, vty, vty, vty,
    ]);
    let (k48_body, _) = b.block(&[]);
    let (k48_done, _) = b.block(&[]);
    let (j4_head, j4_p) = b.block(&[U64]);
    let (j4_body, _) = b.block(&[]);
    let (k44_head, k44_p) = b.block(&[U64, ADDR, ADDR, ADDR, ADDR, ADDR, vty, vty, vty, vty]);
    let (k44_body, _) = b.block(&[]);
    let (k44_done, _) = b.block(&[]);
    let (j1_head, j1_p) = b.block(&[U64]);
    let (j1_body, _) = b.block(&[]);
    let (k41_head, k41_p) = b.block(&[U64, ADDR, ADDR, ADDR, ADDR, ADDR, fty, fty, fty, fty]);
    let (k41_body, _) = b.block(&[]);
    let (k41_done, _) = b.block(&[]);
    let (i4_next, _) = b.block(&[]);

    // 1-row tail for remaining `(end - start) % 4` rows
    let (i1_head, i1_p) = b.block(&[U64]);
    let (i1_body, _) = b.block(&[]);
    let (j14_head, j14_p) = b.block(&[U64]);
    let (j14_body, _) = b.block(&[]);
    let (k14_head, k14_p) = b.block(&[U64, ADDR, ADDR, vty]);
    let (k14_body, _) = b.block(&[]);
    let (k14_done, _) = b.block(&[]);
    let (j11_head, j11_p) = b.block(&[U64]);
    let (j11_body, _) = b.block(&[]);
    let (k11_head, k11_p) = b.block(&[U64, ADDR, ADDR, fty]);
    let (k11_body, _) = b.block(&[]);
    let (k11_done, _) = b.block(&[]);
    let (i1_next, _) = b.block(&[]);

    let (kc_next, _) = b.block(&[]);
    let (jc_next, _) = b.block(&[]);
    let (done, _) = b.block(&[]);

    b.jump(jc_head, vec![zero64]);

    b.at(jc_head);
    let jc = jc_p[0];
    let jc_cond = b.compare(Compare::LessU, jc, n);
    branch(&mut b, jc_cond, jc_body, vec![], done, vec![]);

    b.at(jc_body);
    let jc_plus = b.binary(Binary::Add, jc, nc64);
    let j_end = min_u64(&mut b, jc_plus, n);
    b.jump(kc_head, vec![zero64]);

    b.at(kc_head);
    let kc = kc_p[0];
    let kc_cond = b.compare(Compare::LessU, kc, k);
    branch(&mut b, kc_cond, kc_body, vec![], jc_next, vec![]);

    b.at(kc_body);
    let kc_plus = b.binary(Binary::Add, kc, kc64);
    let k_end = min_u64(&mut b, kc_plus, k);
    let kc_a_off = b.binary(Binary::Mul, kc, a_k_stride);
    let kc_b_off = b.binary(Binary::Mul, kc, row_bytes);
    let b_kc_base = b.binary(Binary::Add, b_ptr, kc_b_off);
    b.jump(i4_head, vec![start]);

    // --- 4-row block loop: while i + 4 <= end ---
    b.at(i4_head);
    let iv = i4_p[0];
    let iv_plus4 = b.binary(Binary::Add, iv, four64);
    let no_i4 = b.compare(Compare::LessU, end, iv_plus4);
    branch(&mut b, no_i4, i1_head, vec![iv], i4_body, vec![]);

    b.at(i4_body);
    let c0_off = b.binary(Binary::Mul, iv, row_bytes);
    let c0_row = b.binary(Binary::Add, c_ptr, c0_off);
    let c1_row = b.binary(Binary::Add, c0_row, row_bytes);
    let c2_row = b.binary(Binary::Add, c0_row, row_bytes_2);
    let c3_row = b.binary(Binary::Add, c0_row, row_bytes_3);

    let a0_i_off = b.binary(Binary::Mul, iv, a_row_stride);
    let a0_base0 = b.binary(Binary::Add, a_ptr, a0_i_off);
    let a0_kc = b.binary(Binary::Add, a0_base0, kc_a_off);
    let a1_kc = b.binary(Binary::Add, a0_kc, a_row_stride);
    let a2_kc = b.binary(Binary::Add, a0_kc, a_row_stride_2);
    let a3_kc = b.binary(Binary::Add, a0_kc, a_row_stride_3);
    b.jump(j8_head, vec![jc]);

    // --- 4×(2*lanes) micro-kernel ---
    b.at(j8_head);
    let j8 = j8_p[0];
    let j8_plus = b.binary(Binary::Add, j8, two_lanes64);
    let no_j8 = b.compare(Compare::LessU, j_end, j8_plus);
    branch(&mut b, no_j8, j4_head, vec![j8], j8_body, vec![]);

    b.at(j8_body);
    let j8_off = b.binary(Binary::Mul, j8, elem64);
    let c00_a = b.binary(Binary::Add, c0_row, j8_off);
    let c01_a = b.binary(Binary::Add, c00_a, sixteen64);
    let c10_a = b.binary(Binary::Add, c1_row, j8_off);
    let c11_a = b.binary(Binary::Add, c10_a, sixteen64);
    let c20_a = b.binary(Binary::Add, c2_row, j8_off);
    let c21_a = b.binary(Binary::Add, c20_a, sixteen64);
    let c30_a = b.binary(Binary::Add, c3_row, j8_off);
    let c31_a = b.binary(Binary::Add, c30_a, sixteen64);

    let init_c00 = b.load(vty, c00_a);
    let init_c01 = b.load(vty, c01_a);
    let init_c10 = b.load(vty, c10_a);
    let init_c11 = b.load(vty, c11_a);
    let init_c20 = b.load(vty, c20_a);
    let init_c21 = b.load(vty, c21_a);
    let init_c30 = b.load(vty, c30_a);
    let init_c31 = b.load(vty, c31_a);
    let b_init_48 = b.binary(Binary::Add, b_kc_base, j8_off);
    b.jump(
        k48_head,
        vec![
            kc, a0_kc, a1_kc, a2_kc, a3_kc, b_init_48, init_c00, init_c01, init_c10, init_c11,
            init_c20, init_c21, init_c30, init_c31,
        ],
    );

    b.at(k48_head);
    let (kk48, pa0, pa1, pa2, pa3, pb48) =
        (k48_p[0], k48_p[1], k48_p[2], k48_p[3], k48_p[4], k48_p[5]);
    let (vc00, vc01, vc10, vc11, vc20, vc21, vc30, vc31) = (
        k48_p[6], k48_p[7], k48_p[8], k48_p[9], k48_p[10], k48_p[11], k48_p[12], k48_p[13],
    );
    let k48_cond = b.compare(Compare::LessU, kk48, k_end);
    branch(&mut b, k48_cond, k48_body, vec![], k48_done, vec![]);

    b.at(k48_body);
    let vb0 = b.load(vty, pb48);
    let pb48_hi = b.binary(Binary::Add, pb48, sixteen64);
    let vb1 = b.load(vty, pb48_hi);

    let sa0 = b.load(fty, pa0);
    let va0 = b.vector_splat(sa0);
    let nc00 = b.vector_float_fused(Fused::MulAdd, va0, vb0, vc00);
    let nc01 = b.vector_float_fused(Fused::MulAdd, va0, vb1, vc01);

    let sa1 = b.load(fty, pa1);
    let va1 = b.vector_splat(sa1);
    let nc10 = b.vector_float_fused(Fused::MulAdd, va1, vb0, vc10);
    let nc11 = b.vector_float_fused(Fused::MulAdd, va1, vb1, vc11);

    let sa2 = b.load(fty, pa2);
    let va2 = b.vector_splat(sa2);
    let nc20 = b.vector_float_fused(Fused::MulAdd, va2, vb0, vc20);
    let nc21 = b.vector_float_fused(Fused::MulAdd, va2, vb1, vc21);

    let sa3 = b.load(fty, pa3);
    let va3 = b.vector_splat(sa3);
    let nc30 = b.vector_float_fused(Fused::MulAdd, va3, vb0, vc30);
    let nc31 = b.vector_float_fused(Fused::MulAdd, va3, vb1, vc31);

    let kk48_n = b.binary(Binary::Add, kk48, one64);
    let pa0_n = b.binary(Binary::Add, pa0, a_k_stride);
    let pa1_n = b.binary(Binary::Add, pa1, a_k_stride);
    let pa2_n = b.binary(Binary::Add, pa2, a_k_stride);
    let pa3_n = b.binary(Binary::Add, pa3, a_k_stride);
    let pb48_n = b.binary(Binary::Add, pb48, row_bytes);
    b.jump(
        k48_head,
        vec![
            kk48_n, pa0_n, pa1_n, pa2_n, pa3_n, pb48_n, nc00, nc01, nc10, nc11, nc20, nc21, nc30,
            nc31,
        ],
    );

    b.at(k48_done);
    b.store(c00_a, vc00);
    b.store(c01_a, vc01);
    b.store(c10_a, vc10);
    b.store(c11_a, vc11);
    b.store(c20_a, vc20);
    b.store(c21_a, vc21);
    b.store(c30_a, vc30);
    b.store(c31_a, vc31);
    b.jump(j8_head, vec![j8_plus]);

    // --- 4×lanes tail ---
    b.at(j4_head);
    let j4 = j4_p[0];
    let j4_plus = b.binary(Binary::Add, j4, lanes64);
    let no_j4 = b.compare(Compare::LessU, j_end, j4_plus);
    branch(&mut b, no_j4, j1_head, vec![j4], j4_body, vec![]);

    b.at(j4_body);
    let j4_off = b.binary(Binary::Mul, j4, elem64);
    let c40_a = b.binary(Binary::Add, c0_row, j4_off);
    let c41_a = b.binary(Binary::Add, c1_row, j4_off);
    let c42_a = b.binary(Binary::Add, c2_row, j4_off);
    let c43_a = b.binary(Binary::Add, c3_row, j4_off);
    let i40 = b.load(vty, c40_a);
    let i41 = b.load(vty, c41_a);
    let i42 = b.load(vty, c42_a);
    let i43 = b.load(vty, c43_a);
    let b_init_44 = b.binary(Binary::Add, b_kc_base, j4_off);
    b.jump(
        k44_head,
        vec![
            kc, a0_kc, a1_kc, a2_kc, a3_kc, b_init_44, i40, i41, i42, i43,
        ],
    );

    b.at(k44_head);
    let (kk44, qa0, qa1, qa2, qa3, pb44) =
        (k44_p[0], k44_p[1], k44_p[2], k44_p[3], k44_p[4], k44_p[5]);
    let (wc0, wc1, wc2, wc3) = (k44_p[6], k44_p[7], k44_p[8], k44_p[9]);
    let k44_cond = b.compare(Compare::LessU, kk44, k_end);
    branch(&mut b, k44_cond, k44_body, vec![], k44_done, vec![]);

    b.at(k44_body);
    let vbb = b.load(vty, pb44);
    let ta0 = b.load(fty, qa0);
    let vta0 = b.vector_splat(ta0);
    let nwc0 = b.vector_float_fused(Fused::MulAdd, vta0, vbb, wc0);

    let ta1 = b.load(fty, qa1);
    let vta1 = b.vector_splat(ta1);
    let nwc1 = b.vector_float_fused(Fused::MulAdd, vta1, vbb, wc1);

    let ta2 = b.load(fty, qa2);
    let vta2 = b.vector_splat(ta2);
    let nwc2 = b.vector_float_fused(Fused::MulAdd, vta2, vbb, wc2);

    let ta3 = b.load(fty, qa3);
    let vta3 = b.vector_splat(ta3);
    let nwc3 = b.vector_float_fused(Fused::MulAdd, vta3, vbb, wc3);

    let kk44_n = b.binary(Binary::Add, kk44, one64);
    let qa0_n = b.binary(Binary::Add, qa0, a_k_stride);
    let qa1_n = b.binary(Binary::Add, qa1, a_k_stride);
    let qa2_n = b.binary(Binary::Add, qa2, a_k_stride);
    let qa3_n = b.binary(Binary::Add, qa3, a_k_stride);
    let pb44_n = b.binary(Binary::Add, pb44, row_bytes);
    b.jump(
        k44_head,
        vec![
            kk44_n, qa0_n, qa1_n, qa2_n, qa3_n, pb44_n, nwc0, nwc1, nwc2, nwc3,
        ],
    );

    b.at(k44_done);
    b.store(c40_a, wc0);
    b.store(c41_a, wc1);
    b.store(c42_a, wc2);
    b.store(c43_a, wc3);
    b.jump(j4_head, vec![j4_plus]);

    // --- 4×1 scalar tail ---
    b.at(j1_head);
    let j1 = j1_p[0];
    let j1_cond = b.compare(Compare::LessU, j1, j_end);
    branch(&mut b, j1_cond, j1_body, vec![], i4_next, vec![]);

    b.at(j1_body);
    let j1_off = b.binary(Binary::Mul, j1, elem64);
    let s40_a = b.binary(Binary::Add, c0_row, j1_off);
    let s41_a = b.binary(Binary::Add, c1_row, j1_off);
    let s42_a = b.binary(Binary::Add, c2_row, j1_off);
    let s43_a = b.binary(Binary::Add, c3_row, j1_off);
    let si0 = b.load(fty, s40_a);
    let si1 = b.load(fty, s41_a);
    let si2 = b.load(fty, s42_a);
    let si3 = b.load(fty, s43_a);
    let b_init_41 = b.binary(Binary::Add, b_kc_base, j1_off);
    b.jump(
        k41_head,
        vec![
            kc, a0_kc, a1_kc, a2_kc, a3_kc, b_init_41, si0, si1, si2, si3,
        ],
    );

    b.at(k41_head);
    let (kk41, ra0, ra1, ra2, ra3, pb41) =
        (k41_p[0], k41_p[1], k41_p[2], k41_p[3], k41_p[4], k41_p[5]);
    let (sc0, sc1, sc2, sc3) = (k41_p[6], k41_p[7], k41_p[8], k41_p[9]);
    let k41_cond = b.compare(Compare::LessU, kk41, k_end);
    branch(&mut b, k41_cond, k41_body, vec![], k41_done, vec![]);

    b.at(k41_body);
    let sb = b.load(fty, pb41);
    let fa0 = b.load(fty, ra0);
    let nsc0 = b.float_fused(Fused::MulAdd, fa0, sb, sc0);
    let fa1 = b.load(fty, ra1);
    let nsc1 = b.float_fused(Fused::MulAdd, fa1, sb, sc1);
    let fa2 = b.load(fty, ra2);
    let nsc2 = b.float_fused(Fused::MulAdd, fa2, sb, sc2);
    let fa3 = b.load(fty, ra3);
    let nsc3 = b.float_fused(Fused::MulAdd, fa3, sb, sc3);

    let kk41_n = b.binary(Binary::Add, kk41, one64);
    let ra0_n = b.binary(Binary::Add, ra0, a_k_stride);
    let ra1_n = b.binary(Binary::Add, ra1, a_k_stride);
    let ra2_n = b.binary(Binary::Add, ra2, a_k_stride);
    let ra3_n = b.binary(Binary::Add, ra3, a_k_stride);
    let pb41_n = b.binary(Binary::Add, pb41, row_bytes);
    b.jump(
        k41_head,
        vec![
            kk41_n, ra0_n, ra1_n, ra2_n, ra3_n, pb41_n, nsc0, nsc1, nsc2, nsc3,
        ],
    );

    b.at(k41_done);
    b.store(s40_a, sc0);
    b.store(s41_a, sc1);
    b.store(s42_a, sc2);
    b.store(s43_a, sc3);
    let j1_n = b.binary(Binary::Add, j1, one64);
    b.jump(j1_head, vec![j1_n]);

    b.at(i4_next);
    b.jump(i4_head, vec![iv_plus4]);

    // --- 1-row tail: while i < end ---
    b.at(i1_head);
    let i1 = i1_p[0];
    let i1_cond = b.compare(Compare::LessU, i1, end);
    branch(&mut b, i1_cond, i1_body, vec![], kc_next, vec![]);

    b.at(i1_body);
    let c1r_off = b.binary(Binary::Mul, i1, row_bytes);
    let c1r_row = b.binary(Binary::Add, c_ptr, c1r_off);
    let a1r_i_off = b.binary(Binary::Mul, i1, a_row_stride);
    let a1r_base = b.binary(Binary::Add, a_ptr, a1r_i_off);
    let a1r_kc = b.binary(Binary::Add, a1r_base, kc_a_off);
    b.jump(j14_head, vec![jc]);

    // 1×lanes SIMD tail
    b.at(j14_head);
    let j14 = j14_p[0];
    let j14_plus = b.binary(Binary::Add, j14, lanes64);
    let no_j14 = b.compare(Compare::LessU, j_end, j14_plus);
    branch(&mut b, no_j14, j11_head, vec![j14], j14_body, vec![]);

    b.at(j14_body);
    let j14_off = b.binary(Binary::Mul, j14, elem64);
    let c14_a = b.binary(Binary::Add, c1r_row, j14_off);
    let ic14 = b.load(vty, c14_a);
    let b_init_14 = b.binary(Binary::Add, b_kc_base, j14_off);
    b.jump(k14_head, vec![kc, a1r_kc, b_init_14, ic14]);

    b.at(k14_head);
    let (kk14, pa14, pb14, vc14) = (k14_p[0], k14_p[1], k14_p[2], k14_p[3]);
    let k14_cond = b.compare(Compare::LessU, kk14, k_end);
    branch(&mut b, k14_cond, k14_body, vec![], k14_done, vec![]);

    b.at(k14_body);
    let vb14 = b.load(vty, pb14);
    let sa14 = b.load(fty, pa14);
    let va14 = b.vector_splat(sa14);
    let nvc14 = b.vector_float_fused(Fused::MulAdd, va14, vb14, vc14);
    let kk14_n = b.binary(Binary::Add, kk14, one64);
    let pa14_n = b.binary(Binary::Add, pa14, a_k_stride);
    let pb14_n = b.binary(Binary::Add, pb14, row_bytes);
    b.jump(k14_head, vec![kk14_n, pa14_n, pb14_n, nvc14]);

    b.at(k14_done);
    b.store(c14_a, vc14);
    b.jump(j14_head, vec![j14_plus]);

    // 1×1 scalar tail
    b.at(j11_head);
    let j11 = j11_p[0];
    let j11_cond = b.compare(Compare::LessU, j11, j_end);
    branch(&mut b, j11_cond, j11_body, vec![], i1_next, vec![]);

    b.at(j11_body);
    let j11_off = b.binary(Binary::Mul, j11, elem64);
    let c11_a = b.binary(Binary::Add, c1r_row, j11_off);
    let ic11 = b.load(fty, c11_a);
    let b_init_11 = b.binary(Binary::Add, b_kc_base, j11_off);
    b.jump(k11_head, vec![kc, a1r_kc, b_init_11, ic11]);

    b.at(k11_head);
    let (kk11, pa11, pb11, sc11) = (k11_p[0], k11_p[1], k11_p[2], k11_p[3]);
    let k11_cond = b.compare(Compare::LessU, kk11, k_end);
    branch(&mut b, k11_cond, k11_body, vec![], k11_done, vec![]);

    b.at(k11_body);
    let sb11 = b.load(fty, pb11);
    let sa11 = b.load(fty, pa11);
    let nsc11 = b.float_fused(Fused::MulAdd, sa11, sb11, sc11);
    let kk11_n = b.binary(Binary::Add, kk11, one64);
    let pa11_n = b.binary(Binary::Add, pa11, a_k_stride);
    let pb11_n = b.binary(Binary::Add, pb11, row_bytes);
    b.jump(k11_head, vec![kk11_n, pa11_n, pb11_n, nsc11]);

    b.at(k11_done);
    b.store(c11_a, sc11);
    let j11_n = b.binary(Binary::Add, j11, one64);
    b.jump(j11_head, vec![j11_n]);

    b.at(i1_next);
    let i1_n = b.binary(Binary::Add, i1, one64);
    b.jump(i1_head, vec![i1_n]);

    b.at(kc_next);
    let kc_n = b.binary(Binary::Add, kc, kc64);
    b.jump(kc_head, vec![kc_n]);

    b.at(jc_next);
    let jc_n = b.binary(Binary::Add, jc, nc64);
    b.jump(jc_head, vec![jc_n]);

    // 2b. Scalar FMA path for B[j, k] (b_trans != 0) when run in scalar evaluator
    b.at(bt_start);
    let (bti_head, bti_p) = b.block(&[U64]);
    let (bti_body, _) = b.block(&[]);
    let (btj_head, btj_p) = b.block(&[U64]);
    let (btj_body, _) = b.block(&[]);
    let (btk_head, btk_p) = b.block(&[U64, ADDR, ADDR, fty]);
    let (btk_body, _) = b.block(&[]);
    let (btk_done, _) = b.block(&[]);
    let (bti_next, _) = b.block(&[]);
    b.jump(bti_head, vec![start]);

    b.at(bti_head);
    let bti = bti_p[0];
    let bti_cond = b.compare(Compare::LessU, bti, end);
    branch(&mut b, bti_cond, bti_body, vec![], done, vec![]);

    b.at(bti_body);
    let btc_row_off = b.binary(Binary::Mul, bti, row_bytes);
    let btc_row = b.binary(Binary::Add, c_ptr, btc_row_off);
    let bta_row_off = b.binary(Binary::Mul, bti, a_row_stride);
    let bta_row = b.binary(Binary::Add, a_ptr, bta_row_off);
    b.jump(btj_head, vec![zero64]);

    b.at(btj_head);
    let btj = btj_p[0];
    let btj_cond = b.compare(Compare::LessU, btj, n);
    branch(&mut b, btj_cond, btj_body, vec![], bti_next, vec![]);

    b.at(btj_body);
    let btj_c_off = b.binary(Binary::Mul, btj, elem64);
    let btc_addr = b.binary(Binary::Add, btc_row, btj_c_off);
    let btj_b_off = b.binary(Binary::Mul, btj, k_bytes);
    let btb_row = b.binary(Binary::Add, b_ptr, btj_b_off);
    b.jump(btk_head, vec![zero64, bta_row, btb_row, zero_f]);

    b.at(btk_head);
    let (btk, bpa, bpb, bacc) = (btk_p[0], btk_p[1], btk_p[2], btk_p[3]);
    let btk_cond = b.compare(Compare::LessU, btk, k);
    branch(&mut b, btk_cond, btk_body, vec![], btk_done, vec![]);

    b.at(btk_body);
    let ba_v = b.load(fty, bpa);
    let bb_v = b.load(fty, bpb);
    let bacc_n = b.float_fused(Fused::MulAdd, ba_v, bb_v, bacc);
    let btk_n = b.binary(Binary::Add, btk, one64);
    let bpa_n = b.binary(Binary::Add, bpa, a_k_stride);
    let bpb_n = b.binary(Binary::Add, bpb, elem64);
    b.jump(btk_head, vec![btk_n, bpa_n, bpb_n, bacc_n]);

    b.at(btk_done);
    b.store(btc_addr, bacc);
    let btj_n = b.binary(Binary::Add, btj, one64);
    b.jump(btj_head, vec![btj_n]);

    b.at(bti_next);
    let bti_n = b.binary(Binary::Add, bti, one64);
    b.jump(bti_head, vec![bti_n]);

    b.at(done);
    b.ret(vec![]);

    let mut f = b.finish(&[]);
    f.name = match fbits {
        FloatBits::F32 => "<gemm_f32_rows>",
        FloatBits::F64 => "<gemm_f64_rows>",
    }
    .to_string();
    f
}
