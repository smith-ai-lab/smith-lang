//! Hand-crafted ARMv9 SME (`smstart` / `fmopa` / `smstop`) 2×2-tile GEMM
//! microkernels for `<gemm_f32_rows>` (`za0.s..za3.s`) and `<gemm_f64_rows>`
//! (`za0.d..za3.d`, dispatched only when `FEAT_SME_F64F64` is present).
//!
//! Uses only standard documented ARMv9 SME and Streaming SVE instructions
//! (never undocumented Apple AMX):
//! - `smstart` (`MSR SVCRSMZA, #1`) / `smstop` (`MSR SVCRSMZA, #0`)
//! - `rdsvl` (runtime Streaming Vector Length `SVL`, works for 128/256/512/1024/2048-bit)
//! - `zero {za}`
//! - `whilelo` predicates (`p0..p3`) for branchless arbitrary-dimension edge masking
//! - `ld1w` / `ld1d` vector loads (`z0..z3`) and ZA horizontal slice loads/stores
//! - `fmopa za0..za3` outer-product accumulate (4 tiles = `2*SVL_e × 2*SVL_e`,
//!   e.g. `32×32` `f32` = 2,048 FLOPs per `k` step on Apple M4)
//!
//! ABI / Streaming-mode safety:
//! - Entering `smstart` and exiting `smstop` zero `V0..V31` (including callee-saved
//!   `D8..D15`). This kernel saves `D8..D15` before `smstart` and restores them
//!   after `smstop`.
//! - Between `smstart` and `smstop`, only integer GPR instructions and legal
//!   Streaming SVE / SME instructions execute (no NEON or legacy scalar FP).

use super::{Asm, EQ, HS, LO, LS, NE, Place, System, X0, X1, X2, X3, X4, X5, X6, X7, XZR};

const X9: u32 = 9;
const X10: u32 = 10;
const X11: u32 = 11;
const X12: u32 = 12;
const X13: u32 = 13;
const X14: u32 = 14;
const X15: u32 = 15;
const X19: u32 = 19;
const X20: u32 = 20;
const X21: u32 = 21;
const X22: u32 = 22;
const X23: u32 = 23;
const X24: u32 = 24;
const X25: u32 = 25;
const X26: u32 = 26;
const X27: u32 = 27;
const X28: u32 = 28;
const X29: u32 = 29;

// Fixed header frame layout (16-byte aligned, 288 bytes), anchored by X29.
// Dynamic stack-resident packing panels are reserved below X29 only for the
// exact `k_alloc * two_svl_bytes` needed (0 bytes for TN, 8 KB for 64x64 NN,
// up to 32 KB for 256x256+ NN or dual-packed NT/TT), with zero heap/mmap.
const SAVE_GP_BASE: u32 = 0; // X19..X29: 11 * 8 = 88 bytes [0..88)
const SAVE_FP_BASE: u32 = 88; // D8..D15:   8 * 8 = 64 bytes [88..152)

const H_START: u32 = 152;
const H_END: u32 = 160;
const H_A_ROW_STRIDE: u32 = 168;
const H_A_K_STRIDE: u32 = 176;
const H_B_K_BYTES: u32 = 184;
const H_SVL_BYTES: u32 = 192;
const H_TWO_SVL_BYTES: u32 = 200;
const H_TWO_SVL_E: u32 = 208;
const H_KC_STEP: u32 = 216;
const H_B_PACK_PTR: u32 = 224;
const H_KC: u32 = 232;
const H_K_LEN: u32 = 240;
const H_I: u32 = 248;
const H_A_PANEL_PTR: u32 = 256;
const H_B_KC_BASE: u32 = 264;
const H_J: u32 = 272;
const H_C_ROW_BASE: u32 = 280;
const SME_HEADER_BYTES: u32 = 288;

const PACK_BYTES_DUAL: u32 = 16_384;
const PACK_BYTES_SINGLE: u32 = 32_768;
pub(super) const SME_FRAME_BYTES: u32 = SME_HEADER_BYTES + PACK_BYTES_SINGLE; // 33,056 max

const SME_KC_MAX_DUAL: u32 = 128;
const SME_KC_MAX_SINGLE: u32 = 256;

/// Standard ARMv9 SME instruction encodings.
pub(super) mod enc {
    /// `smstart` (`MSR SVCRSMZA, #1`): enters Streaming SVE mode and enables ZA.
    pub const SMSTART: u32 = 0xd503_477f;
    /// `smstop` (`MSR SVCRSMZA, #0`): exits Streaming SVE mode and disables ZA.
    pub const SMSTOP: u32 = 0xd503_467f;
    /// `zero {za}`: zeros the entire ZA array (`za0.s..za3.s` / `za0.d..za7.d`).
    pub const ZERO_ZA: u32 = 0xc008_00ff;

    /// `sub sp, sp, xm` (`SUB SP, SP, Xm, UXTX #0`): dynamic stack reservation.
    pub const fn sub_sp_reg(rm: u32) -> u32 {
        0xcb20_63ff | ((rm & 0x1f) << 16)
    }

    /// `mov sp, xn` (`ADD SP, Xn, #0`): restores `SP` from a base register.
    pub const fn mov_sp_from(rn: u32) -> u32 {
        0x9100_001f | ((rn & 0x1f) << 5)
    }

    /// `mov xd, sp` (`ADD Xd, SP, #0`): reads `SP` into a general-purpose register.
    pub const fn mov_from_sp(rd: u32) -> u32 {
        0x9100_03e0 | (rd & 0x1f)
    }

    /// `rdsvl xd, #imm6`: reads Streaming Vector Length in bytes × `imm6`.
    pub const fn rdsvl(rd: u32, imm6: i32) -> u32 {
        0x04bf_5800 | (((imm6 as u32) & 0x3f) << 5) | (rd & 0x1f)
    }

    /// `whilelo pd.<s|d>, xn, xm`: 64-bit unsigned `<` predicate generation.
    pub const fn whilelo(double: bool, pd: u32, rn: u32, rm: u32) -> u32 {
        let base = if double { 0x25e0_1c00 } else { 0x25a0_1c00 };
        base | ((rm & 0x1f) << 16) | ((rn & 0x1f) << 5) | (pd & 0xf)
    }

    /// `ld1w {zt.s}, pg/z, [xn{, #imm4, mul vl}]` or `ld1d {zt.d}, pg/z, [xn{, #imm4, mul vl}]`.
    pub const fn ld1_z(double: bool, zt: u32, pg: u32, rn: u32, imm4: i32) -> u32 {
        let base = if double { 0xa5e0_a000 } else { 0xa540_a000 };
        base | (((imm4 as u32) & 0xf) << 16) | ((pg & 7) << 10) | ((rn & 0x1f) << 5) | (zt & 0x1f)
    }

    /// `fmopa za<da>.<s|d>, pn/m, pm/m, zn.<s|d>, zm.<s|d>`.
    pub const fn fmopa(double: bool, zada: u32, pn: u32, pm: u32, zn: u32, zm: u32) -> u32 {
        let base = if double { 0x80c0_0000 } else { 0x8080_0000 };
        let tile = if double { zada & 7 } else { zada & 3 };
        base | ((zm & 0x1f) << 16) | ((pm & 7) << 13) | ((pn & 7) << 10) | ((zn & 0x1f) << 5) | tile
    }

    /// `ld1{w|d} {za<zat>h.<s|d>[w<12+rv>, #off]}, pg/z, [xn{, xm, lsl #<2|3>}]`.
    /// Passing `rm = 31` (`XZR`) selects the unindexed `[xn]` form.
    pub const fn ld1_za_h(
        double: bool,
        zat: u32,
        rv: u32,
        pg: u32,
        rn: u32,
        rm: u32,
        off: u32,
    ) -> u32 {
        let msz = if double { 3 } else { 2 };
        let low = if double {
            ((zat & 7) << 1) | (off & 1)
        } else {
            ((zat & 3) << 2) | (off & 3)
        };
        0xe000_0000
            | (msz << 22)
            | ((rm & 0x1f) << 16)
            | ((rv & 3) << 13)
            | ((pg & 7) << 10)
            | ((rn & 0x1f) << 5)
            | low
    }

    /// `st1{w|d} {za<zat>h.<s|d>[w<12+rv>, #off]}, pg, [xn{, xm, lsl #<2|3>}]`.
    /// Passing `rm = 31` (`XZR`) selects the unindexed `[xn]` form.
    pub const fn st1_za_h(
        double: bool,
        zat: u32,
        rv: u32,
        pg: u32,
        rn: u32,
        rm: u32,
        off: u32,
    ) -> u32 {
        let msz = if double { 3 } else { 2 };
        let low = if double {
            ((zat & 7) << 1) | (off & 1)
        } else {
            ((zat & 3) << 2) | (off & 3)
        };
        0xe020_0000
            | (msz << 22)
            | ((rm & 0x1f) << 16)
            | ((rv & 3) << 13)
            | ((pg & 7) << 10)
            | ((rn & 0x1f) << 5)
            | low
    }

    /// `st1{w|d} {za<zat>v.<s|d>[w<12+rv>, #off]}, pg, [xn{, xm, lsl #<2|3>}]`.
    /// Passing `rm = 31` (`XZR`) selects the unindexed `[xn]` form.
    pub const fn st1_za_v(
        double: bool,
        zat: u32,
        rv: u32,
        pg: u32,
        rn: u32,
        rm: u32,
        off: u32,
    ) -> u32 {
        st1_za_h(double, zat, rv, pg, rn, rm, off) | (1 << 15)
    }
}

/// Emits an unrolled ZA slice transfer loop (`4×` for `f32` via `#0..#3`,
/// `2×` for `f64` via `#0..#1`) with a 1-slice tail for arbitrary `count_reg`.
///
/// Advances `ptr_reg` by `stride_reg` on each slice and uses `X12` (`w12`) as
/// the ZA slice index and `X15` as the remaining count.
fn emit_za_slice_loop(
    asm: &mut Asm,
    double: bool,
    count_reg: u32,
    ptr_reg: u32,
    stride_reg: u32,
    emit_slice: impl Fn(&mut Asm, u32),
) {
    let step: u32 = if double { 2 } else { 4 };
    let vec_loop = asm.label();
    let tail_check = asm.label();
    let tail_loop = asm.label();
    let done = asm.label();

    asm.mov_w(X12, 0);
    asm.mov(X15, count_reg);
    asm.cmp_imm(X15, step);
    asm.cond(LO, tail_check);

    asm.bind(vec_loop);
    for off in 0..step {
        emit_slice(asm, off);
        asm.add(ptr_reg, ptr_reg, stride_reg);
    }
    asm.add_or_sub_imm(false, X12, X12, step);
    asm.subs_imm(X15, X15, step);
    asm.cmp_imm(X15, step);
    asm.cond(HS, vec_loop);

    asm.bind(tail_check);
    asm.cbz(X15, done);

    asm.bind(tail_loop);
    emit_slice(asm, 0);
    asm.add(ptr_reg, ptr_reg, stride_reg);
    asm.add_or_sub_imm(false, X12, X12, 1);
    asm.subs_imm(X15, X15, 1);
    asm.cond(NE, tail_loop);

    asm.bind(done);
}

/// Emits a vectorized ARMv9 SME hardware ZA-tile transpose-pack loop:
/// transposes `src[0..rows, 0..k_len]` (row stride `X4`) into
/// `dst[0..k_len, 0..rows]` (slice stride `X5 = two_svl_bytes`) by loading
/// `SVL_e`-wide horizontal strips into `za0h`/`za1h` and storing them back as
/// vertical slices from `za0v`/`za1v` (unrolled 4× for `f32`, 2× for `f64`).
///
/// Expects:
/// - `X0 = src_base`, `X1 = dst_base`, `X2 = rows` (`1 <= rows <= 2*svl_e`),
///   `X3 = k_len` (`>= 1`), `X4 = src_stride`, `X5 = dst_stride`,
///   `X6 = svl_e`, `X7 = svl_bytes`.
/// - `p_top = whilelo(0, rows)`, `p_bot = whilelo(svl_e, rows)`.
///
/// Clobbers `X0`, `X1`, `X9..X15`, and `p4` (preserves `p0..p3` and `X19..X29`).
fn emit_za_transpose_pack(asm: &mut Asm, double: bool, p_top: u32, p_bot: u32) {
    let strip_loop = asm.label();
    let store_vert = asm.label();

    asm.mov(X9, X3); // k_rem_total = k_len
    asm.bind(strip_loop);
    // k_cur = min(k_rem_total, svl_e)
    asm.cmp(X9, X6);
    asm.csel(X10, X9, X6, LO);
    // p4 = whilelo(0, k_cur)
    asm.word(enc::whilelo(double, 4, XZR, X10));

    // Load top m0_cnt = min(rows, svl_e) rows horizontally into za0h.
    asm.cmp(X2, X6);
    asm.csel(X11, X2, X6, LO);
    asm.mov(X13, X0);
    emit_za_slice_loop(asm, double, X11, X13, X4, |asm, off| {
        asm.word(enc::ld1_za_h(double, 0, 0, 4, X13, XZR, off));
    });

    // Load bottom m1_cnt = rows - svl_e rows horizontally into za1h if rows > svl_e.
    asm.cmp(X2, X6);
    asm.cond(LS, store_vert);
    asm.sub_reg(X11, X2, X6);
    emit_za_slice_loop(asm, double, X11, X13, X4, |asm, off| {
        asm.word(enc::ld1_za_h(double, 1, 0, 4, X13, XZR, off));
    });

    // Store k_cur vertical slices from za0v and za1v into dst.
    asm.bind(store_vert);
    emit_za_slice_loop(asm, double, X10, X1, X5, |asm, off| {
        asm.word(enc::st1_za_v(double, 0, 0, p_top, X1, XZR, off));
        asm.word(enc::st1_za_v(double, 1, 0, p_bot, X1, X6, off));
    });

    // Advance src by svl_bytes and decrement k_rem_total by k_cur.
    asm.add(X0, X0, X7);
    asm.sub_reg(X9, X9, X10);
    asm.cbnz(X9, strip_loop);
}

#[inline]
fn header_slot(disp: u32) -> Place {
    Place::Displaced {
        base: X29,
        disp: disp as i32,
    }
}

#[inline]
fn ctx_slot(disp: i32) -> Place {
    Place::Displaced { base: X28, disp }
}

/// Emits the complete ARMv9 SME 2×2-tile `fmopa` GEMM row-slice function.
///
/// Expects `X0 = start`, `X1 = end`, `X2 = ctx`. Preserves `X19..X29`,
/// `D8..D15`, `X30`, and `SP`, and returns via `ret`.
pub(super) fn emit_sme_gemm_rows<S: System>(asm: &mut Asm, double: bool) {
    let elem: u32 = if double { 8 } else { 4 };
    let elem_shift: u32 = if double { 3 } else { 2 };

    // Reserve only the 288-byte fixed header frame up front; packing scratch is
    // reserved dynamically below X29 only for the exact panel size needed.
    asm.reserve_stack(SME_HEADER_BYTES);

    let saved_gp = [X19, X20, X21, X22, X23, X24, X25, X26, X27, X28, X29];
    for (idx, &r) in saved_gp.iter().enumerate() {
        asm.store(Place::Frame(SAVE_GP_BASE + (idx as u32) * 8), r, 8);
    }
    asm.word(enc::mov_from_sp(X29)); // X29 = fixed header frame base

    let epilogue_no_fp = asm.label();

    // Quick exit if start >= end.
    asm.cmp(X0, X1);
    asm.cond(HS, epilogue_no_fp);

    asm.mov(X28, X2); // keep ctx pointer in X28 (zero ctx copies to stack)
    asm.store(header_slot(H_START), X0, 8);
    asm.store(header_slot(H_END), X1, 8);

    // Load n (X9), k (X10), m (X11), a_trans (X12).
    asm.load(X9, 8, false, ctx_slot(32)); // n
    asm.cbz(X9, epilogue_no_fp);
    asm.lsl_imm(X23, X9, elem_shift); // X23 = c_row_bytes = n * elem (constant!)

    asm.load(X10, 8, false, ctx_slot(40)); // k
    let k_nonzero = asm.label();
    asm.cbnz(X10, k_nonzero);

    // If k == 0, zero C[start..end, 0..n] with integer stores and return without
    // entering Streaming SVE mode.
    asm.load(X19, 8, false, ctx_slot(0)); // c_ptr
    asm.sub_reg(X9, X1, X0); // rows = end - start
    asm.mul_reg(X10, X0, X23);
    asm.add(X10, X19, X10); // row_ptr = c_ptr + start * c_row_bytes
    let z_row = asm.label();
    let z_word = asm.label();
    let z_next = asm.label();
    asm.bind(z_row);
    asm.mov(X11, X10);
    asm.mov(X12, X23);
    asm.bind(z_word);
    asm.cbz(X12, z_next);
    asm.store(Place::At(X11), XZR, elem);
    asm.add_or_sub_imm(false, X11, X11, elem);
    asm.add_or_sub_imm(true, X12, X12, elem);
    asm.branch(z_word);
    asm.bind(z_next);
    asm.add(X10, X10, X23);
    asm.subs_imm(X9, X9, 1);
    asm.cond(NE, z_row);
    asm.branch(epilogue_no_fp);

    asm.bind(k_nonzero);

    // b_k_bytes = k * elem (X9), m_bytes = m * elem (X11).
    asm.lsl_imm(X9, X10, elem_shift);
    asm.store(header_slot(H_B_K_BYTES), X9, 8);
    asm.load(X11, 8, false, ctx_slot(24)); // m
    asm.lsl_imm(X11, X11, elem_shift);

    // a_row_stride / a_k_stride based on a_trans.
    asm.load(X12, 8, false, ctx_slot(48)); // a_trans
    asm.mov_w(X13, elem as u16);
    asm.cmp_imm(X12, 0);
    asm.csel(X14, X9, X13, EQ); // a_row_stride = (a_trans == 0) ? k*elem : elem
    asm.csel(X15, X13, X11, EQ); // a_k_stride   = (a_trans == 0) ? elem   : m*elem
    asm.store(header_slot(H_A_ROW_STRIDE), X14, 8);
    asm.store(header_slot(H_A_K_STRIDE), X15, 8);

    // Save callee-saved D8..D15 BEFORE `smstart` (entering/exiting Streaming
    // SVE mode zeros V0..V31).
    for idx in 0..8u32 {
        asm.float_store(header_slot(SAVE_FP_BASE + idx * 8), 8 + idx, 8);
    }

    // =========================================================================
    // Enter ARMv9 Streaming SVE + ZA mode.
    // ONLY integer GPR and Streaming SVE/SME instructions until `smstop`!
    // =========================================================================
    asm.word(enc::SMSTART);

    // Read runtime Streaming Vector Length in bytes (`svl_bytes`).
    asm.word(enc::rdsvl(X9, 1)); // svl_bytes (16, 32, 64, 128, or 256)
    asm.lsr_imm(X24, X9, elem_shift); // X24 = svl_e (constant!)
    asm.lsl_imm(X11, X9, 1); // two_svl_bytes = 2 * svl_bytes
    asm.lsl_imm(X12, X24, 1); // two_svl_e = 2 * svl_e
    asm.store(header_slot(H_SVL_BYTES), X9, 8);
    asm.store(header_slot(H_TWO_SVL_BYTES), X11, 8);
    asm.store(header_slot(H_TWO_SVL_E), X12, 8);

    // Compute `kc_step` and reserve only the exact L1-minimal stack packing
    // buffer needed for this shape and transpose combination:
    // - TN (`a_trans != 0 && b_trans == 0`): 0 bytes reserved, `kc_step = k`
    // - NN (`a_trans == 0 && b_trans == 0`): single 32 KB cap (`kc_step <= 256`),
    //   reserving `min(k, kc_step) * two_svl_bytes` (8 KB for 64x64, 32 KB for
    //   256x256 in one single `kc` pass with zero C reloads!)
    // - NT / TT (`b_trans != 0`): 16 KB per panel (`kc_step <= 128`), reserving
    //   `1` or `2` panels of `min(k, kc_step) * two_svl_bytes`.
    let alloc_b_trans = asm.label();
    let alloc_tn = asm.label();
    let alloc_done = asm.label();

    asm.load(X10, 8, false, ctx_slot(40)); // k
    asm.load(X12, 8, false, ctx_slot(48)); // a_trans
    asm.load(X13, 8, false, ctx_slot(56)); // b_trans
    asm.cbnz(X13, alloc_b_trans);
    asm.cbnz(X12, alloc_tn);

    // NN (a_trans == 0, b_trans == 0): only A_PACK at SP, up to 32 KB.
    asm.mov_w(X14, PACK_BYTES_SINGLE as u16);
    asm.udiv(X14, X14, X11); // PACK_BYTES_SINGLE / two_svl_bytes
    asm.mov_w(X15, SME_KC_MAX_SINGLE as u16);
    asm.cmp(X14, X15);
    asm.csel(X14, X14, X15, LO); // kc_step
    asm.store(header_slot(H_KC_STEP), X14, 8);
    asm.cmp(X10, X14);
    asm.csel(X15, X10, X14, LO); // k_alloc = min(k, kc_step)
    asm.mul_reg(X15, X15, X11); // pack_bytes = k_alloc * two_svl_bytes (mult of 32)
    asm.word(enc::sub_sp_reg(X15));
    asm.branch(alloc_done);

    // TN (a_trans != 0, b_trans == 0): zero packing, single pass over all K!
    asm.bind(alloc_tn);
    asm.store(header_slot(H_KC_STEP), X10, 8);
    asm.branch(alloc_done);

    // NT / TT (b_trans != 0): up to 16 KB per panel.
    asm.bind(alloc_b_trans);
    asm.mov_w(X14, PACK_BYTES_DUAL as u16);
    asm.udiv(X14, X14, X11);
    asm.mov_w(X15, SME_KC_MAX_DUAL as u16);
    asm.cmp(X14, X15);
    asm.csel(X14, X14, X15, LO); // kc_step
    asm.store(header_slot(H_KC_STEP), X14, 8);
    asm.cmp(X10, X14);
    asm.csel(X15, X10, X14, LO); // k_alloc = min(k, kc_step)
    asm.mul_reg(X15, X15, X11); // one_panel = k_alloc * two_svl_bytes
    let alloc_tt = asm.label();
    asm.cbnz(X12, alloc_tt);
    // NT: reserve 2 * one_panel (A_PACK at SP, B_PACK at SP + one_panel).
    asm.lsl_imm(X9, X15, 1);
    asm.word(enc::sub_sp_reg(X9));
    asm.word(enc::mov_from_sp(X9));
    asm.add(X9, X9, X15);
    asm.store(header_slot(H_B_PACK_PTR), X9, 8);
    asm.branch(alloc_done);
    // TT: reserve one_panel (B_PACK at SP).
    asm.bind(alloc_tt);
    asm.word(enc::sub_sp_reg(X15));
    asm.word(enc::mov_from_sp(X9));
    asm.store(header_slot(H_B_PACK_PTR), X9, 8);

    asm.bind(alloc_done);
    let _ = S::STACK_BY_PAGE;

    // =========================================================================
    // Outer loop: kc = 0; kc < k; kc += kc_step
    // =========================================================================
    let sme_done = asm.label();
    let kc_loop = asm.label();
    let kc_next = asm.label();

    asm.mov_w(X9, 0);
    asm.store(header_slot(H_KC), X9, 8);

    asm.bind(kc_loop);
    asm.load(X9, 8, false, header_slot(H_KC));
    asm.load(X10, 8, false, ctx_slot(40)); // k
    asm.cmp(X9, X10);
    asm.cond(HS, sme_done);

    // k_len = min(kc + kc_step, k) - kc
    asm.load(X11, 8, false, header_slot(H_KC_STEP));
    asm.add(X11, X9, X11);
    asm.cmp(X11, X10);
    asm.csel(X11, X11, X10, LO);
    asm.sub_reg(X11, X11, X9);
    asm.store(header_slot(H_K_LEN), X11, 8);

    // Precompute b_kc_base = b_ptr + kc * c_row_bytes once per kc (for b_trans == 0).
    asm.mul_reg(X11, X9, X23);
    asm.load(X12, 8, false, ctx_slot(16)); // b_ptr
    asm.add(X11, X11, X12);
    asm.store(header_slot(H_B_KC_BASE), X11, 8);

    // =========================================================================
    // Middle loop: i = start; i < end; i += two_svl_e
    // =========================================================================
    let i_loop = asm.label();
    let i_next = asm.label();

    asm.load(X9, 8, false, header_slot(H_START));
    asm.store(header_slot(H_I), X9, 8);

    asm.bind(i_loop);
    asm.load(X19, 8, false, header_slot(H_I));
    asm.load(X10, 8, false, header_slot(H_END));
    asm.cmp(X19, X10);
    asm.cond(HS, kc_next);

    // X25 = m_len = min(end - i, two_svl_e) (kept in X25 across j_loop!).
    asm.sub_reg(X25, X10, X19);
    asm.load(X12, 8, false, header_slot(H_TWO_SVL_E));
    asm.cmp(X25, X12);
    asm.csel(X25, X25, X12, LO);

    // Row predicates for the 2×2 ZA tile:
    //   p0 = whilelo(0, m_len)       (top tiles za0, za1)
    //   p1 = whilelo(svl_e, m_len)   (bottom tiles za2, za3)
    asm.word(enc::whilelo(double, 0, XZR, X25));
    asm.word(enc::whilelo(double, 1, X24, X25));

    // Precompute c_row_base = c_ptr + i * c_row_bytes once per i tile!
    asm.mul_reg(X11, X19, X23);
    asm.load(X12, 8, false, ctx_slot(0)); // c_ptr
    asm.add(X11, X11, X12);
    asm.store(header_slot(H_C_ROW_BASE), X11, 8);

    // Prepare A panel (either direct when a_trans != 0, or vectorized ZA
    // transpose-packed into SP once per (kc, i) and reused across all j tiles!).
    // Keeps `X26 = a_panel_stride` in register across the entire j_loop.
    let a_direct_path = asm.label();
    let a_panel_ready = asm.label();
    asm.load(X12, 8, false, ctx_slot(48)); // a_trans
    asm.cbnz(X12, a_direct_path);

    // a_trans == 0: vectorized ZA transpose-pack A[i..i+m_len, kc..kc+k_len]
    // into SP with slice stride X26 = two_svl_bytes.
    asm.word(enc::mov_from_sp(X1));
    asm.store(header_slot(H_A_PANEL_PTR), X1, 8);
    asm.load(X26, 8, false, header_slot(H_TWO_SVL_BYTES));

    // X0 = a_ptr + i * a_row_stride + kc * elem
    asm.load(X4, 8, false, header_slot(H_A_ROW_STRIDE));
    asm.mul_reg(X0, X19, X4);
    asm.load(X9, 8, false, header_slot(H_KC));
    asm.lsl_imm(X9, X9, elem_shift);
    asm.add(X0, X0, X9);
    asm.load(X9, 8, false, ctx_slot(8)); // a_ptr
    asm.add(X0, X0, X9);

    asm.mov(X2, X25); // rows = m_len
    asm.load(X3, 8, false, header_slot(H_K_LEN));
    asm.mov(X5, X26); // dst_stride = two_svl_bytes
    asm.mov(X6, X24); // svl_e
    asm.load(X7, 8, false, header_slot(H_SVL_BYTES));
    emit_za_transpose_pack(asm, double, 0, 1);
    asm.branch(a_panel_ready);

    // a_trans != 0: A^T[kc, i..i+m_len] is already contiguous along M!
    asm.bind(a_direct_path);
    asm.load(X26, 8, false, header_slot(H_A_K_STRIDE));
    asm.load(X14, 8, false, header_slot(H_KC));
    asm.mul_reg(X14, X14, X26);
    asm.lsl_imm(X15, X19, elem_shift);
    asm.add(X14, X14, X15);
    asm.load(X15, 8, false, ctx_slot(8)); // a_ptr
    asm.add(X14, X14, X15);
    asm.store(header_slot(H_A_PANEL_PTR), X14, 8);

    asm.bind(a_panel_ready);

    // =========================================================================
    // Inner tile loop: j = 0; j < n; j += two_svl_e
    // Keeps X22 = c_tile_base, X23 = c_row_bytes, X24 = svl_e, X25 = m_len,
    // X26 = a_panel_stride in registers across all j iterations!
    // =========================================================================
    let j_loop = asm.label();

    asm.mov_w(X9, 0);
    asm.store(header_slot(H_J), X9, 8);
    asm.load(X22, 8, false, header_slot(H_C_ROW_BASE)); // c_tile_base

    asm.bind(j_loop);
    asm.load(X9, 8, false, header_slot(H_J)); // j
    asm.load(X10, 8, false, ctx_slot(32)); // n
    asm.cmp(X9, X10);
    asm.cond(HS, i_next);

    // n_len = min(n - j, two_svl_e)
    asm.sub_reg(X11, X10, X9);
    asm.load(X12, 8, false, header_slot(H_TWO_SVL_E));
    asm.cmp(X11, X12);
    asm.csel(X11, X11, X12, LO);

    // Column predicates for the 2×2 ZA tile:
    //   p2 = whilelo(0, n_len)       (left tiles za0, za2)
    //   p3 = whilelo(svl_e, n_len)   (right tiles za1, za3)
    asm.word(enc::whilelo(double, 2, XZR, X11));
    asm.word(enc::whilelo(double, 3, X24, X11));

    // Set up B panel: X20 = b_panel_ptr, X21 = b_panel_stride.
    let b_pack_path = asm.label();
    let b_panel_ready = asm.label();
    asm.load(X12, 8, false, ctx_slot(56)); // b_trans
    asm.cbnz(X12, b_pack_path);

    // b_trans == 0: B[kc, j..j+n_len] is already contiguous along N!
    asm.mov(X21, X23); // b_panel_stride = c_row_bytes
    asm.load(X20, 8, false, header_slot(H_B_KC_BASE));
    asm.lsl_imm(X14, X9, elem_shift);
    asm.add(X20, X20, X14);
    asm.branch(b_panel_ready);

    // b_trans != 0: vectorized ZA transpose-pack B_T[j..j+n_len, kc..kc+k_len]
    // into b_pack with slice stride = two_svl_bytes.
    asm.bind(b_pack_path);
    asm.load(X20, 8, false, header_slot(H_B_PACK_PTR));
    asm.load(X21, 8, false, header_slot(H_TWO_SVL_BYTES));

    // X0 = b_ptr + j * b_k_bytes + kc * elem
    asm.load(X4, 8, false, header_slot(H_B_K_BYTES));
    asm.mul_reg(X0, X9, X4);
    asm.load(X13, 8, false, header_slot(H_KC));
    asm.lsl_imm(X13, X13, elem_shift);
    asm.add(X0, X0, X13);
    asm.load(X13, 8, false, ctx_slot(16)); // b_ptr
    asm.add(X0, X0, X13);

    asm.mov(X1, X20); // dst_base = b_pack
    asm.mov(X2, X11); // rows = n_len
    asm.load(X3, 8, false, header_slot(H_K_LEN)); // k_len
    asm.mov(X5, X21); // dst_stride = two_svl_bytes
    asm.mov(X6, X24); // svl_e
    asm.load(X7, 8, false, header_slot(H_SVL_BYTES));
    emit_za_transpose_pack(asm, double, 2, 3);

    asm.bind(b_panel_ready);

    // Initialize ZA tiles: zero on first kc slice, otherwise reload partial C.
    let za_load_c = asm.label();
    let za_ready = asm.label();
    asm.load(X9, 8, false, header_slot(H_KC));
    asm.cbnz(X9, za_load_c);
    asm.word(enc::ZERO_ZA);
    asm.branch(za_ready);

    asm.bind(za_load_c);
    // m0_cnt = min(m_len, svl_e)
    asm.cmp(X25, X24);
    asm.csel(X14, X25, X24, LO);
    asm.mov(X13, X22);
    emit_za_slice_loop(asm, double, X14, X13, X23, |asm, off| {
        asm.word(enc::ld1_za_h(double, 0, 0, 2, X13, XZR, off));
        asm.word(enc::ld1_za_h(double, 1, 0, 3, X13, X24, off));
    });

    // Load bottom tiles za2, za3 if m_len > svl_e.
    asm.cmp(X25, X24);
    asm.cond(LS, za_ready);
    asm.sub_reg(X14, X25, X24); // m1_cnt = m_len - svl_e
    emit_za_slice_loop(asm, double, X14, X13, X23, |asm, off| {
        asm.word(enc::ld1_za_h(double, 2, 0, 2, X13, XZR, off));
        asm.word(enc::ld1_za_h(double, 3, 0, 3, X13, X24, off));
    });

    asm.bind(za_ready);

    // =========================================================================
    // Inner k loop: 2× unrolled software-pipelined 2×2 ZA tile outer-product
    // accumulate (8 fmopa per 2 k steps, overlapping k+1 loads into z4..z7
    // with k fmopa on z0..z3).
    //   X19 = pa, X26 = a_panel_stride
    //   X20 = pb, X21 = b_panel_stride
    //   X27 = k_len, X14 = k_pairs
    // =========================================================================
    asm.load(X19, 8, false, header_slot(H_A_PANEL_PTR));
    asm.load(X27, 8, false, header_slot(H_K_LEN));

    let k_loop2 = asm.label();
    let k_tail = asm.label();
    let k_done = asm.label();
    asm.lsr_imm(X14, X27, 1); // k_pairs = k_len >> 1
    asm.cbz(X14, k_tail);

    asm.bind(k_loop2);
    asm.word(enc::ld1_z(double, 0, 0, X19, 0)); // z0 = A_k[0..svl_e]
    asm.word(enc::ld1_z(double, 1, 1, X19, 1)); // z1 = A_k[svl_e..2*svl_e]
    asm.word(enc::ld1_z(double, 2, 2, X20, 0)); // z2 = B_k[0..svl_e]
    asm.word(enc::ld1_z(double, 3, 3, X20, 1)); // z3 = B_k[svl_e..2*svl_e]
    asm.add(X19, X19, X26);
    asm.add(X20, X20, X21);
    asm.word(enc::ld1_z(double, 4, 0, X19, 0)); // z4 = A_{k+1}[0..svl_e]
    asm.word(enc::ld1_z(double, 5, 1, X19, 1)); // z5 = A_{k+1}[svl_e..2*svl_e]
    asm.word(enc::ld1_z(double, 6, 2, X20, 0)); // z6 = B_{k+1}[0..svl_e]
    asm.word(enc::ld1_z(double, 7, 3, X20, 1)); // z7 = B_{k+1}[svl_e..2*svl_e]
    asm.word(enc::fmopa(double, 0, 0, 2, 0, 2)); // za0 += z0 (x) z2
    asm.word(enc::fmopa(double, 1, 0, 3, 0, 3)); // za1 += z0 (x) z3
    asm.word(enc::fmopa(double, 2, 1, 2, 1, 2)); // za2 += z1 (x) z2
    asm.word(enc::fmopa(double, 3, 1, 3, 1, 3)); // za3 += z1 (x) z3
    asm.add(X19, X19, X26);
    asm.add(X20, X20, X21);
    asm.word(enc::fmopa(double, 0, 0, 2, 4, 6)); // za0 += z4 (x) z6
    asm.word(enc::fmopa(double, 1, 0, 3, 4, 7)); // za1 += z4 (x) z7
    asm.word(enc::fmopa(double, 2, 1, 2, 5, 6)); // za2 += z5 (x) z6
    asm.word(enc::fmopa(double, 3, 1, 3, 5, 7)); // za3 += z5 (x) z7
    asm.subs_imm(X14, X14, 1);
    asm.cond(NE, k_loop2);

    asm.bind(k_tail);
    asm.extract_bit(X14, X27, 0);
    asm.cbz(X14, k_done);
    asm.word(enc::ld1_z(double, 0, 0, X19, 0));
    asm.word(enc::ld1_z(double, 1, 1, X19, 1));
    asm.word(enc::ld1_z(double, 2, 2, X20, 0));
    asm.word(enc::ld1_z(double, 3, 3, X20, 1));
    asm.word(enc::fmopa(double, 0, 0, 2, 0, 2));
    asm.word(enc::fmopa(double, 1, 0, 3, 0, 3));
    asm.word(enc::fmopa(double, 2, 1, 2, 1, 2));
    asm.word(enc::fmopa(double, 3, 1, 3, 1, 3));
    asm.bind(k_done);

    // =========================================================================
    // Store ZA tiles za0..za3 back to C[i..i+m_len, j..j+n_len].
    // =========================================================================
    asm.cmp(X25, X24);
    asm.csel(X14, X25, X24, LO);
    asm.mov(X13, X22);
    emit_za_slice_loop(asm, double, X14, X13, X23, |asm, off| {
        asm.word(enc::st1_za_h(double, 0, 0, 2, X13, XZR, off));
        asm.word(enc::st1_za_h(double, 1, 0, 3, X13, X24, off));
    });

    let j_next = asm.label();
    asm.cmp(X25, X24);
    asm.cond(LS, j_next);
    asm.sub_reg(X14, X25, X24);
    emit_za_slice_loop(asm, double, X14, X13, X23, |asm, off| {
        asm.word(enc::st1_za_h(double, 2, 0, 2, X13, XZR, off));
        asm.word(enc::st1_za_h(double, 3, 0, 3, X13, X24, off));
    });

    // Next j tile
    asm.bind(j_next);
    asm.load(X9, 8, false, header_slot(H_J));
    asm.load(X10, 8, false, header_slot(H_TWO_SVL_E));
    asm.add(X9, X9, X10);
    asm.store(header_slot(H_J), X9, 8);
    asm.load(X11, 8, false, header_slot(H_TWO_SVL_BYTES));
    asm.add(X22, X22, X11); // c_tile_base += two_svl_bytes
    asm.branch(j_loop);

    // Next i tile
    asm.bind(i_next);
    asm.load(X19, 8, false, header_slot(H_I));
    asm.load(X9, 8, false, header_slot(H_TWO_SVL_E));
    asm.add(X19, X19, X9);
    asm.store(header_slot(H_I), X19, 8);
    asm.branch(i_loop);

    // Next kc slice
    asm.bind(kc_next);
    asm.load(X9, 8, false, header_slot(H_KC));
    asm.load(X10, 8, false, header_slot(H_KC_STEP));
    asm.add(X9, X9, X10);
    asm.store(header_slot(H_KC), X9, 8);
    asm.branch(kc_loop);

    // =========================================================================
    // Free dynamic pack buffer, exit Streaming SVE mode, and restore D8..D15
    // + X19..X29.
    // =========================================================================
    asm.bind(sme_done);
    asm.word(enc::mov_sp_from(X29));
    asm.word(enc::SMSTOP);
    for idx in 0..8u32 {
        asm.float_load(8 + idx, 8, header_slot(SAVE_FP_BASE + idx * 8));
    }

    asm.bind(epilogue_no_fp);
    for (idx, &r) in saved_gp.iter().enumerate() {
        asm.load(r, 8, false, Place::Frame(SAVE_GP_BASE + (idx as u32) * 8));
    }
    asm.release_stack(SME_HEADER_BYTES);
    asm.ret();
}

#[cfg(test)]
mod tests {
    use super::enc;

    #[test]
    fn sme_instruction_encodings_match_armv9_isa() {
        // smstart (MSR SVCRSMZA, #1) and smstop (MSR SVCRSMZA, #0)
        assert_eq!(enc::SMSTART, 0xd503_477f);
        assert_eq!(enc::SMSTOP, 0xd503_467f);
        // zero {za}
        assert_eq!(enc::ZERO_ZA, 0xc008_00ff);
        // Dynamic stack helpers: sub sp, sp, x15; mov sp, x29; mov x29, sp
        assert_eq!(enc::sub_sp_reg(15), 0xcb2f_63ff);
        assert_eq!(enc::mov_sp_from(29), 0x9100_03bf);
        assert_eq!(enc::mov_from_sp(29), 0x9100_03fd);
        // rdsvl x9, #1
        assert_eq!(enc::rdsvl(9, 1), 0x04bf_5829);
        // whilelo p0.s, xzr, x11 and whilelo p2.d, xzr, x11
        assert_eq!(enc::whilelo(false, 0, 31, 11), 0x25ab_1fe0);
        assert_eq!(enc::whilelo(true, 2, 31, 11), 0x25eb_1fe2);
        // ld1w {z0.s}, p0/z, [x19] and ld1w {z1.s}, p1/z, [x19, #1, mul vl]
        assert_eq!(enc::ld1_z(false, 0, 0, 19, 0), 0xa540_a260);
        assert_eq!(enc::ld1_z(false, 1, 1, 19, 1), 0xa541_a661);
        // ld1d {z2.d}, p2/z, [x20] and ld1d {z3.d}, p3/z, [x20, #1, mul vl]
        assert_eq!(enc::ld1_z(true, 2, 2, 20, 0), 0xa5e0_aa82);
        assert_eq!(enc::ld1_z(true, 3, 3, 20, 1), 0xa5e1_ae83);
        // fmopa za0.s, p0/m, p2/m, z0.s, z2.s and fmopa za3.d, p1/m, p3/m, z1.d, z3.d
        assert_eq!(enc::fmopa(false, 0, 0, 2, 0, 2), 0x8082_4000);
        assert_eq!(enc::fmopa(true, 3, 1, 3, 1, 3), 0x80c3_6423);
        // ld1w {za0h.s[w12, #0/#3]}, p2/z, [x13] and st1w {za1h.s[w12, #0]}, p3, [x13, x24, lsl #2]
        assert_eq!(enc::ld1_za_h(false, 0, 0, 2, 13, 31, 0), 0xe09f_09a0);
        assert_eq!(enc::ld1_za_h(false, 0, 0, 2, 13, 31, 3), 0xe09f_09a3);
        assert_eq!(enc::st1_za_h(false, 1, 0, 3, 13, 24, 0), 0xe0b8_0da4);
        // ld1d {za2h.d[w12, #0]}, p2/z, [x13] and st1d {za3h.d[w12, #0/#1]}, p3, [x13, x24, lsl #3]
        assert_eq!(enc::ld1_za_h(true, 2, 0, 2, 13, 31, 0), 0xe0df_09a4);
        assert_eq!(enc::st1_za_h(true, 3, 0, 3, 13, 24, 0), 0xe0f8_0da6);
        assert_eq!(enc::st1_za_h(true, 3, 0, 3, 13, 24, 1), 0xe0f8_0da7);
        // st1w {za0v.s[w12, #0]}, p0, [x1] and st1w {za1v.s[w12, #0/#2]}, p1, [x1, x6, lsl #2]
        assert_eq!(enc::st1_za_v(false, 0, 0, 0, 1, 31, 0), 0xe0bf_8020);
        assert_eq!(enc::st1_za_v(false, 1, 0, 1, 1, 6, 0), 0xe0a6_8424);
        assert_eq!(enc::st1_za_v(false, 1, 0, 1, 1, 6, 2), 0xe0a6_8426);
        // st1d {za0v.d[w12, #0]}, p0, [x1] and st1d {za1v.d[w12, #0]}, p1, [x1, x6, lsl #3]
        assert_eq!(enc::st1_za_v(true, 0, 0, 0, 1, 31, 0), 0xe0ff_8020);
        assert_eq!(enc::st1_za_v(true, 1, 0, 1, 1, 6, 0), 0xe0e6_8422);
    }
}
