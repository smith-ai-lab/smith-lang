//! Hand-crafted 128-bit ARM64 NEON + indexed `fmla` cache-tiled
//! register-blocked GEMM microkernels for `<gemm_f32_rows>` (8×8) and
//! `<gemm_f64_rows>` (8×4).
//!
//! NEON and its fused multiply-add (`fmla`) are mandatory on every ARM64 chip
//! (Linux arm64, macOS arm64, Windows arm64, and freestanding `aarch64-none`).
//!
//! Calling convention (Smith internal arm64 ABI):
//! - `X0`: `start: u64` (first output row, inclusive)
//! - `X1`: `end: u64`   (last output row, exclusive)
//! - `X2`: `ctx: Address` (64-byte struct:
//!   `[c_ptr, a_ptr, b_ptr, m, n, k, a_trans, b_trans]`)
//! - Preserves callee-saved GP registers (`X19..X28`) and never touches
//!   `X18`, `X29`, `X30`, or callee-saved vector registers `V8..V15`.

use super::{Asm, EQ, HI, HS, LO, NE, Place, System, X0, X1, X2, X3, X4, X5, X6, X7, X8, X30};
use crate::scalar::Fused;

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

const GEMM_NC: u32 = 64;
const GEMM_KC_F32: u32 = 64;
const GEMM_KC_F64: u32 = 32;

// Stack frame layout (16-byte aligned, total 16672 bytes).
const SAVE_BASE: u32 = 0; // X19..X28: 10 * 8 = 80 bytes [0..80)

const S_C_PTR: u32 = 80;
const S_A_PTR: u32 = 88;
const S_B_PTR: u32 = 96;
const S_N: u32 = 104;
const S_K: u32 = 112;
const S_B_TRANS: u32 = 120;
const S_START: u32 = 128;
const S_END: u32 = 136;
const S_C_ROW_BYTES: u32 = 144;
const S_A_ROW_STRIDE: u32 = 152;
const S_A_K_STRIDE: u32 = 160;
const S_B_K_BYTES: u32 = 168;
const S_JC: u32 = 176;
const S_N_LEN: u32 = 184;
const S_KC: u32 = 192;
const S_K_LEN: u32 = 200;
const S_B_TILE_PTR: u32 = 208;
const S_B_TILE_STRIDE: u32 = 216;
const S_I: u32 = 224;

const B_PACK_OFF: u32 = 288; // 16-byte aligned
const B_PACK_BYTES: u32 = 16_384; // 64*64*4 (f32) or 64*32*8 (f64)
const FRAME_BYTES: u32 = B_PACK_OFF + B_PACK_BYTES;

impl Asm {
    pub(super) fn mul_reg(&mut self, rd: u32, rn: u32, rm: u32) {
        self.three(0x9b00_7c00, rd, rn, rm);
    }

    pub(super) fn sub_reg(&mut self, rd: u32, rn: u32, rm: u32) {
        self.three(0xcb00_0000, rd, rn, rm);
    }

    /// `subs rd, rn, #imm12` (sets flags).
    pub(super) fn subs_imm(&mut self, rd: u32, rn: u32, imm: u32) {
        debug_assert!(imm < 4096);
        self.word(0xf100_0000 | (imm << 10) | (rn << 5) | rd);
    }

    /// `lsl rd, rn, #shift` (`ubfm rd, rn, #(64 - shift), #(63 - shift)`).
    pub(super) fn lsl_imm(&mut self, rd: u32, rn: u32, shift: u32) {
        let immr = (64 - shift) & 63;
        let imms = 63 - shift;
        self.word(0xd340_0000 | (immr << 16) | (imms << 10) | (rn << 5) | rd);
    }

    /// `movi vd.2d, #0` (zeros a 128-bit NEON vector register).
    fn neon_zero(&mut self, rd: u32) {
        self.word(0x6f00_e400 | rd);
    }

    /// `fmla vd.4s, vn.4s, vm.s[0]` (double=false) or
    /// `fmla vd.2d, vn.2d, vm.d[0]` (double=true). `rm` must be in `0..16`.
    fn fmla_elem0(&mut self, double: bool, rd: u32, rn: u32, rm: u32) {
        debug_assert!(rm < 16);
        let base = if double { 0x4fc0_1000 } else { 0x4f80_1000 };
        self.word(base | (rm << 16) | (rn << 5) | rd);
    }
}

/// Emits the complete ARM64 GEMM row-slice function: when the target supports
/// runtime SME detection (`S::HAS_SME`), probes SME once per process and
/// dispatches to the ARMv9 SME `fmopa` microkernel when available, falling back
/// cleanly to the 128-bit NEON `fmla` microkernel otherwise.
pub(super) fn emit_gemm_rows<S: System>(asm: &mut Asm, double: bool) -> u32 {
    let sme_entry = if S::HAS_SME {
        let entry = asm.label();
        asm.reserve_stack(32);
        asm.store(Place::Frame(0), X0, 8);
        asm.store(Place::Frame(8), X1, 8);
        asm.store(Place::Frame(16), X2, 8);
        asm.store(Place::Frame(24), X30, 8);
        S::sme_caps(asm);
        // bit 1 = FEAT_SME (f32), bit 2 = FEAT_SME_F64F64 (f64)
        asm.extract_bit(X9, X0, if double { 2 } else { 1 });
        asm.load(X0, 8, false, Place::Frame(0));
        asm.load(X1, 8, false, Place::Frame(8));
        asm.load(X2, 8, false, Place::Frame(16));
        asm.load(X30, 8, false, Place::Frame(24));
        asm.release_stack(32);
        asm.cbnz(X9, entry);
        Some(entry)
    } else {
        None
    };

    let elem: u32 = if double { 8 } else { 4 };
    let elem_shift: u32 = if double { 3 } else { 2 };
    let lanes: u32 = if double { 2 } else { 4 };
    let two_lanes: u32 = lanes * 2;
    let kc_tile: u32 = if double { GEMM_KC_F64 } else { GEMM_KC_F32 };

    if S::STACK_BY_PAGE {
        asm.reserve_stack_by_page(FRAME_BYTES);
    } else {
        asm.reserve_stack(FRAME_BYTES);
    }

    let saved_regs = [X19, X20, X21, X22, X23, X24, X25, X26, X27, X28];
    for (idx, &r) in saved_regs.iter().enumerate() {
        asm.store(Place::Frame(SAVE_BASE + (idx as u32) * 8), r, 8);
    }

    let epilogue = asm.label();

    // Quick exit if start >= end.
    asm.cmp(X0, X1);
    asm.cond(HS, epilogue);

    asm.store(Place::Frame(S_START), X0, 8);
    asm.store(Place::Frame(S_END), X1, 8);

    // Load ctx fields from X2: [c_ptr, a_ptr, b_ptr, m, n, k, a_trans, b_trans].
    asm.load(X19, 8, false, Place::At(X2)); // c_ptr
    asm.store(Place::Frame(S_C_PTR), X19, 8);
    asm.load(X20, 8, false, Place::Displaced { base: X2, disp: 8 }); // a_ptr
    asm.store(Place::Frame(S_A_PTR), X20, 8);
    asm.load(X21, 8, false, Place::Displaced { base: X2, disp: 16 }); // b_ptr
    asm.store(Place::Frame(S_B_PTR), X21, 8);
    asm.load(X22, 8, false, Place::Displaced { base: X2, disp: 24 }); // m
    asm.load(X23, 8, false, Place::Displaced { base: X2, disp: 32 }); // n
    asm.store(Place::Frame(S_N), X23, 8);
    asm.load(X24, 8, false, Place::Displaced { base: X2, disp: 40 }); // k
    asm.store(Place::Frame(S_K), X24, 8);
    asm.load(X25, 8, false, Place::Displaced { base: X2, disp: 48 }); // a_trans
    asm.load(X26, 8, false, Place::Displaced { base: X2, disp: 56 }); // b_trans
    asm.store(Place::Frame(S_B_TRANS), X26, 8);

    // If n == 0, nothing to do.
    asm.cbz(X23, epilogue);

    // c_row_bytes = n * elem (X27)
    asm.lsl_imm(X27, X23, elem_shift);
    asm.store(Place::Frame(S_C_ROW_BYTES), X27, 8);

    // b_k_bytes = k * elem (X9)
    asm.lsl_imm(X9, X24, elem_shift);
    asm.store(Place::Frame(S_B_K_BYTES), X9, 8);

    // m_bytes = m * elem (X10)
    asm.lsl_imm(X10, X22, elem_shift);

    // a_row_stride / a_k_stride based on a_trans (X25).
    asm.mov_w(X11, elem as u16);
    asm.cmp_imm(X25, 0);
    asm.csel(X12, X9, X11, EQ); // a_row_stride = (a_trans == 0) ? k*elem : elem
    asm.csel(X13, X11, X10, EQ); // a_k_stride   = (a_trans == 0) ? elem   : m*elem
    asm.store(Place::Frame(S_A_ROW_STRIDE), X12, 8);
    asm.store(Place::Frame(S_A_K_STRIDE), X13, 8);

    // =========================================================================
    // 1. Zero-initialize C[start..end, 0..n] using 128-bit `str q0`.
    //    X0 = start, X1 = end, X19 = c_ptr, X27 = c_row_bytes.
    // =========================================================================
    asm.neon_zero(0);
    asm.sub_reg(X9, X1, X0); // rows = end - start
    asm.mul_reg(X10, X0, X27);
    asm.add(X10, X19, X10); // row_ptr = c_ptr + start * c_row_bytes

    let z_row_loop = asm.label();
    let z_vec_loop = asm.label();
    let z_rem_loop = asm.label();
    let z_row_next = asm.label();

    asm.bind(z_row_loop);
    asm.mov(X11, X10); // cur
    asm.mov(X12, X27); // rem bytes

    asm.bind(z_vec_loop);
    asm.cmp_imm(X12, 16);
    asm.cond(LO, z_rem_loop);
    asm.vector_store(Place::At(X11), 0);
    asm.add_or_sub_imm(false, X11, X11, 16);
    asm.add_or_sub_imm(true, X12, X12, 16);
    asm.branch(z_vec_loop);

    asm.bind(z_rem_loop);
    asm.cbz(X12, z_row_next);
    asm.float_store(Place::At(X11), 0, elem);
    asm.add_or_sub_imm(false, X11, X11, elem);
    asm.add_or_sub_imm(true, X12, X12, elem);
    asm.branch(z_rem_loop);

    asm.bind(z_row_next);
    asm.add(X10, X10, X27);
    asm.subs_imm(X9, X9, 1);
    asm.cond(NE, z_row_loop);

    // If k == 0, C is already zeroed; return.
    asm.cbz(X24, epilogue);

    // =========================================================================
    // 2. Cache-tiled loops: jc (NC=64) -> kc (KC=64/32) -> i8/i1 -> j
    // =========================================================================
    let jc_loop = asm.label();
    let kc_loop = asm.label();
    let kc_next = asm.label();
    let jc_next = asm.label();

    asm.mov_w(X9, 0);
    asm.store(Place::Frame(S_JC), X9, 8);

    asm.bind(jc_loop);
    asm.load(X9, 8, false, Place::Frame(S_JC));
    asm.load(X10, 8, false, Place::Frame(S_N));
    asm.cmp(X9, X10);
    asm.cond(HS, epilogue);

    // j_end = min(jc + NC, n), n_len = j_end - jc
    asm.add_or_sub_imm(false, X11, X9, GEMM_NC);
    asm.cmp(X11, X10);
    asm.csel(X11, X11, X10, LO);
    asm.sub_reg(X11, X11, X9);
    asm.store(Place::Frame(S_N_LEN), X11, 8);

    asm.mov_w(X9, 0);
    asm.store(Place::Frame(S_KC), X9, 8);

    asm.bind(kc_loop);
    asm.load(X9, 8, false, Place::Frame(S_KC));
    asm.load(X10, 8, false, Place::Frame(S_K));
    asm.cmp(X9, X10);
    asm.cond(HS, jc_next);

    // k_len = min(kc + KC, k) - kc
    asm.add_or_sub_imm(false, X11, X9, kc_tile);
    asm.cmp(X11, X10);
    asm.csel(X11, X11, X10, LO);
    asm.sub_reg(X11, X11, X9);
    asm.store(Place::Frame(S_K_LEN), X11, 8);

    // Set up b_tile_ptr and b_tile_stride (pack B tile into stack buffer if b_trans != 0).
    let b_pack_path = asm.label();
    let b_tile_ready = asm.label();
    asm.load(X12, 8, false, Place::Frame(S_B_TRANS));
    asm.cmp_imm(X12, 0);
    asm.cond(NE, b_pack_path);

    // b_trans == 0: b_tile_ptr = b_ptr + kc * c_row_bytes + jc * elem, stride = c_row_bytes.
    asm.load(X13, 8, false, Place::Frame(S_C_ROW_BYTES));
    asm.mul_reg(X14, X9, X13); // kc * c_row_bytes
    asm.load(X15, 8, false, Place::Frame(S_JC));
    asm.lsl_imm(X15, X15, elem_shift);
    asm.add(X14, X14, X15);
    asm.load(X15, 8, false, Place::Frame(S_B_PTR));
    asm.add(X14, X14, X15);
    asm.store(Place::Frame(S_B_TILE_PTR), X14, 8);
    asm.store(Place::Frame(S_B_TILE_STRIDE), X13, 8);
    asm.branch(b_tile_ready);

    // b_trans != 0: transpose-pack B[jc..j_end, kc..k_end] -> b_pack[0..k_len, 0..n_len].
    asm.bind(b_pack_path);
    asm.stack_address(X12, B_PACK_OFF); // b_pack base
    asm.store(Place::Frame(S_B_TILE_PTR), X12, 8);
    asm.load(X13, 8, false, Place::Frame(S_N_LEN));
    asm.lsl_imm(X14, X13, elem_shift); // b_tile_stride = n_len * elem
    asm.store(Place::Frame(S_B_TILE_STRIDE), X14, 8);

    // src_row = b_ptr + jc * b_k_bytes + kc * elem
    asm.load(X15, 8, false, Place::Frame(S_B_K_BYTES));
    asm.load(X0, 8, false, Place::Frame(S_JC));
    asm.mul_reg(X0, X0, X15);
    asm.load(X1, 8, false, Place::Frame(S_KC));
    asm.lsl_imm(X1, X1, elem_shift);
    asm.add(X0, X0, X1);
    asm.load(X2, 8, false, Place::Frame(S_B_PTR));
    asm.add(X0, X0, X2); // X0 = src_row

    let pack_j_loop = asm.label();
    let pack_k_loop = asm.label();
    asm.load(X3, 8, false, Place::Frame(S_K_LEN)); // X3 = k_len
    asm.bind(pack_j_loop);
    asm.mov(X4, X0); // src
    asm.mov(X5, X12); // dst
    asm.mov(X6, X3); // k_cnt
    asm.bind(pack_k_loop);
    asm.load(X7, elem, false, Place::At(X4));
    asm.store(Place::At(X5), X7, elem);
    asm.add_or_sub_imm(false, X4, X4, elem);
    asm.add(X5, X5, X14);
    asm.subs_imm(X6, X6, 1);
    asm.cond(NE, pack_k_loop);
    asm.add(X0, X0, X15); // next B row (b_k_bytes)
    asm.add_or_sub_imm(false, X12, X12, elem); // next b_pack col
    asm.subs_imm(X13, X13, 1);
    asm.cond(NE, pack_j_loop);

    asm.bind(b_tile_ready);

    // =========================================================================
    // 3. Row loop: 8 rows at a time (i8), then 1 row at a time (i1).
    // =========================================================================
    asm.load(X9, 8, false, Place::Frame(S_START));
    asm.store(Place::Frame(S_I), X9, 8);

    let i8_loop = asm.label();
    let i1_loop = asm.label();

    asm.bind(i8_loop);
    asm.load(X19, 8, false, Place::Frame(S_I));
    asm.add_or_sub_imm(false, X9, X19, 8);
    asm.load(X10, 8, false, Place::Frame(S_END));
    asm.cmp(X9, X10);
    asm.cond(HI, i1_loop); // if i + 8 > end -> 1-row tail

    // X20 = c_base = c_ptr + i * c_row_bytes + jc * elem
    asm.load(X22, 8, false, Place::Frame(S_C_ROW_BYTES));
    asm.mul_reg(X20, X19, X22);
    asm.load(X9, 8, false, Place::Frame(S_JC));
    asm.lsl_imm(X9, X9, elem_shift);
    asm.add(X20, X20, X9);
    asm.load(X10, 8, false, Place::Frame(S_C_PTR));
    asm.add(X20, X20, X10);

    // X21 = a_base = a_ptr + i * a_row_stride + kc * a_k_stride
    asm.load(X23, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.mul_reg(X21, X19, X23);
    asm.load(X9, 8, false, Place::Frame(S_KC));
    asm.load(X10, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mul_reg(X9, X9, X10);
    asm.add(X21, X21, X9);
    asm.load(X11, 8, false, Place::Frame(S_A_PTR));
    asm.add(X21, X21, X11);

    // X24 = j_rel = 0, X25 = n_len, X26 = b_tile_ptr, X27 = b_tile_stride, X28 = k_len
    asm.mov_w(X24, 0);
    asm.load(X25, 8, false, Place::Frame(S_N_LEN));
    asm.load(X26, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.load(X27, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(X28, 8, false, Place::Frame(S_K_LEN));

    // --- 8×(2*lanes) NEON FMLA microkernel (16 accumulators v16..v31) ---
    let j8_2v_loop = asm.label();
    let j8_1v_check = asm.label();
    let j8_1s_loop = asm.label();
    let i8_next = asm.label();

    asm.bind(j8_2v_loop);
    asm.add_or_sub_imm(false, X9, X24, two_lanes);
    asm.cmp(X9, X25);
    asm.cond(HI, j8_1v_check);

    // Load 16 vector accumulators (v16..v31) from C[i+0..i+7, jc+j_rel .. +2*lanes].
    asm.lsl_imm(X12, X24, elem_shift); // j_bytes
    asm.add(X13, X20, X12);
    for row in 0..8u32 {
        if row > 0 {
            asm.add(X13, X13, X22);
        }
        asm.vector_load(16 + row * 2, Place::At(X13));
        asm.vector_load(
            16 + row * 2 + 1,
            Place::Displaced {
                base: X13,
                disp: 16,
            },
        );
    }

    // Set up pa0..pa7 in X0..X7, pb in X8, a_k_stride in X9, b_tile_stride in X10, k_len in X11.
    asm.mov(X0, X21);
    asm.add(X1, X0, X23);
    asm.add(X2, X1, X23);
    asm.add(X3, X2, X23);
    asm.add(X4, X3, X23);
    asm.add(X5, X4, X23);
    asm.add(X6, X5, X23);
    asm.add(X7, X6, X23);
    asm.add(X8, X26, X12);
    asm.load(X9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mov(X10, X27);
    asm.mov(X11, X28);

    let k8_2v = asm.label();
    asm.bind(k8_2v);
    asm.vector_load(0, Place::At(X8));
    asm.vector_load(1, Place::Displaced { base: X8, disp: 16 });

    // Rows 0..4
    asm.float_load(2, elem, Place::At(X0));
    asm.float_load(3, elem, Place::At(X1));
    asm.float_load(4, elem, Place::At(X2));
    asm.float_load(5, elem, Place::At(X3));
    asm.fmla_elem0(double, 16, 0, 2);
    asm.fmla_elem0(double, 17, 1, 2);
    asm.fmla_elem0(double, 18, 0, 3);
    asm.fmla_elem0(double, 19, 1, 3);
    asm.fmla_elem0(double, 20, 0, 4);
    asm.fmla_elem0(double, 21, 1, 4);
    asm.fmla_elem0(double, 22, 0, 5);
    asm.fmla_elem0(double, 23, 1, 5);

    // Rows 4..8
    asm.float_load(2, elem, Place::At(X4));
    asm.float_load(3, elem, Place::At(X5));
    asm.float_load(4, elem, Place::At(X6));
    asm.float_load(5, elem, Place::At(X7));
    asm.fmla_elem0(double, 24, 0, 2);
    asm.fmla_elem0(double, 25, 1, 2);
    asm.fmla_elem0(double, 26, 0, 3);
    asm.fmla_elem0(double, 27, 1, 3);
    asm.fmla_elem0(double, 28, 0, 4);
    asm.fmla_elem0(double, 29, 1, 4);
    asm.fmla_elem0(double, 30, 0, 5);
    asm.fmla_elem0(double, 31, 1, 5);

    for pa in [X0, X1, X2, X3, X4, X5, X6, X7] {
        asm.add(pa, pa, X9);
    }
    asm.add(X8, X8, X10);
    asm.subs_imm(X11, X11, 1);
    asm.cond(NE, k8_2v);

    // Store 16 vector accumulators back to C.
    asm.add(X13, X20, X12);
    for row in 0..8u32 {
        if row > 0 {
            asm.add(X13, X13, X22);
        }
        asm.vector_store(Place::At(X13), 16 + row * 2);
        asm.vector_store(
            Place::Displaced {
                base: X13,
                disp: 16,
            },
            16 + row * 2 + 1,
        );
    }

    asm.add_or_sub_imm(false, X24, X24, two_lanes);
    asm.branch(j8_2v_loop);

    // --- 8×(1*lanes) tail ---
    asm.bind(j8_1v_check);
    asm.add_or_sub_imm(false, X9, X24, lanes);
    asm.cmp(X9, X25);
    asm.cond(HI, j8_1s_loop);

    asm.lsl_imm(X12, X24, elem_shift);
    asm.add(X13, X20, X12);
    for row in 0..8u32 {
        if row > 0 {
            asm.add(X13, X13, X22);
        }
        asm.vector_load(16 + row, Place::At(X13));
    }

    asm.mov(X0, X21);
    asm.add(X1, X0, X23);
    asm.add(X2, X1, X23);
    asm.add(X3, X2, X23);
    asm.add(X4, X3, X23);
    asm.add(X5, X4, X23);
    asm.add(X6, X5, X23);
    asm.add(X7, X6, X23);
    asm.add(X8, X26, X12);
    asm.load(X9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mov(X10, X27);
    asm.mov(X11, X28);

    let k8_1v = asm.label();
    asm.bind(k8_1v);
    asm.vector_load(0, Place::At(X8));
    asm.float_load(2, elem, Place::At(X0));
    asm.float_load(3, elem, Place::At(X1));
    asm.float_load(4, elem, Place::At(X2));
    asm.float_load(5, elem, Place::At(X3));
    asm.fmla_elem0(double, 16, 0, 2);
    asm.fmla_elem0(double, 17, 0, 3);
    asm.fmla_elem0(double, 18, 0, 4);
    asm.fmla_elem0(double, 19, 0, 5);
    asm.float_load(2, elem, Place::At(X4));
    asm.float_load(3, elem, Place::At(X5));
    asm.float_load(4, elem, Place::At(X6));
    asm.float_load(5, elem, Place::At(X7));
    asm.fmla_elem0(double, 20, 0, 2);
    asm.fmla_elem0(double, 21, 0, 3);
    asm.fmla_elem0(double, 22, 0, 4);
    asm.fmla_elem0(double, 23, 0, 5);

    for pa in [X0, X1, X2, X3, X4, X5, X6, X7] {
        asm.add(pa, pa, X9);
    }
    asm.add(X8, X8, X10);
    asm.subs_imm(X11, X11, 1);
    asm.cond(NE, k8_1v);

    asm.add(X13, X20, X12);
    for row in 0..8u32 {
        if row > 0 {
            asm.add(X13, X13, X22);
        }
        asm.vector_store(Place::At(X13), 16 + row);
    }
    asm.add_or_sub_imm(false, X24, X24, lanes);

    // --- 8×1 scalar tail ---
    asm.bind(j8_1s_loop);
    asm.cmp(X24, X25);
    asm.cond(HS, i8_next);

    asm.lsl_imm(X12, X24, elem_shift);
    asm.add(X13, X20, X12);
    for row in 0..8u32 {
        if row > 0 {
            asm.add(X13, X13, X22);
        }
        asm.float_load(16 + row, elem, Place::At(X13));
    }

    asm.mov(X0, X21);
    asm.add(X1, X0, X23);
    asm.add(X2, X1, X23);
    asm.add(X3, X2, X23);
    asm.add(X4, X3, X23);
    asm.add(X5, X4, X23);
    asm.add(X6, X5, X23);
    asm.add(X7, X6, X23);
    asm.add(X8, X26, X12);
    asm.load(X9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mov(X10, X27);
    asm.mov(X11, X28);

    let k8_1s = asm.label();
    asm.bind(k8_1s);
    asm.float_load(0, elem, Place::At(X8));
    for (idx, pa) in [X0, X1, X2, X3, X4, X5, X6, X7].into_iter().enumerate() {
        let acc = 16 + idx as u32;
        asm.float_load(2, elem, Place::At(pa));
        asm.float_fused(Fused::MulAdd, elem, acc, 2, 0, acc);
        asm.add(pa, pa, X9);
    }
    asm.add(X8, X8, X10);
    asm.subs_imm(X11, X11, 1);
    asm.cond(NE, k8_1s);

    asm.add(X13, X20, X12);
    for row in 0..8u32 {
        if row > 0 {
            asm.add(X13, X13, X22);
        }
        asm.float_store(Place::At(X13), 16 + row, elem);
    }
    asm.add_or_sub_imm(false, X24, X24, 1);
    asm.branch(j8_1s_loop);

    asm.bind(i8_next);
    asm.add_or_sub_imm(false, X19, X19, 8);
    asm.store(Place::Frame(S_I), X19, 8);
    asm.branch(i8_loop);

    // =========================================================================
    // 4. 1-row tail: while i < end
    // =========================================================================
    asm.bind(i1_loop);
    asm.load(X19, 8, false, Place::Frame(S_I));
    asm.load(X10, 8, false, Place::Frame(S_END));
    asm.cmp(X19, X10);
    asm.cond(HS, kc_next);

    // X20 = c_base, X21 = a_base
    asm.load(X22, 8, false, Place::Frame(S_C_ROW_BYTES));
    asm.mul_reg(X20, X19, X22);
    asm.load(X9, 8, false, Place::Frame(S_JC));
    asm.lsl_imm(X9, X9, elem_shift);
    asm.add(X20, X20, X9);
    asm.load(X10, 8, false, Place::Frame(S_C_PTR));
    asm.add(X20, X20, X10);

    asm.load(X23, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.mul_reg(X21, X19, X23);
    asm.load(X9, 8, false, Place::Frame(S_KC));
    asm.load(X10, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mul_reg(X9, X9, X10);
    asm.add(X21, X21, X9);
    asm.load(X11, 8, false, Place::Frame(S_A_PTR));
    asm.add(X21, X21, X11);

    asm.mov_w(X24, 0);
    asm.load(X25, 8, false, Place::Frame(S_N_LEN));
    asm.load(X26, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.load(X27, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(X28, 8, false, Place::Frame(S_K_LEN));

    let j1_2v_loop = asm.label();
    let j1_1v_check = asm.label();
    let j1_1s_loop = asm.label();
    let i1_next = asm.label();

    // --- 1×(2*lanes) ---
    asm.bind(j1_2v_loop);
    asm.add_or_sub_imm(false, X9, X24, two_lanes);
    asm.cmp(X9, X25);
    asm.cond(HI, j1_1v_check);

    asm.lsl_imm(X12, X24, elem_shift);
    asm.add(X13, X20, X12);
    asm.vector_load(16, Place::At(X13));
    asm.vector_load(
        17,
        Place::Displaced {
            base: X13,
            disp: 16,
        },
    );

    asm.mov(X0, X21);
    asm.add(X8, X26, X12);
    asm.load(X9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mov(X10, X27);
    asm.mov(X11, X28);

    let k1_2v = asm.label();
    asm.bind(k1_2v);
    asm.vector_load(0, Place::At(X8));
    asm.vector_load(1, Place::Displaced { base: X8, disp: 16 });
    asm.float_load(2, elem, Place::At(X0));
    asm.fmla_elem0(double, 16, 0, 2);
    asm.fmla_elem0(double, 17, 1, 2);
    asm.add(X0, X0, X9);
    asm.add(X8, X8, X10);
    asm.subs_imm(X11, X11, 1);
    asm.cond(NE, k1_2v);

    asm.vector_store(Place::At(X13), 16);
    asm.vector_store(
        Place::Displaced {
            base: X13,
            disp: 16,
        },
        17,
    );
    asm.add_or_sub_imm(false, X24, X24, two_lanes);
    asm.branch(j1_2v_loop);

    // --- 1×(1*lanes) ---
    asm.bind(j1_1v_check);
    asm.add_or_sub_imm(false, X9, X24, lanes);
    asm.cmp(X9, X25);
    asm.cond(HI, j1_1s_loop);

    asm.lsl_imm(X12, X24, elem_shift);
    asm.add(X13, X20, X12);
    asm.vector_load(16, Place::At(X13));

    asm.mov(X0, X21);
    asm.add(X8, X26, X12);
    asm.load(X9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mov(X10, X27);
    asm.mov(X11, X28);

    let k1_1v = asm.label();
    asm.bind(k1_1v);
    asm.vector_load(0, Place::At(X8));
    asm.float_load(2, elem, Place::At(X0));
    asm.fmla_elem0(double, 16, 0, 2);
    asm.add(X0, X0, X9);
    asm.add(X8, X8, X10);
    asm.subs_imm(X11, X11, 1);
    asm.cond(NE, k1_1v);

    asm.vector_store(Place::At(X13), 16);
    asm.add_or_sub_imm(false, X24, X24, lanes);

    // --- 1×1 scalar ---
    asm.bind(j1_1s_loop);
    asm.cmp(X24, X25);
    asm.cond(HS, i1_next);

    asm.lsl_imm(X12, X24, elem_shift);
    asm.add(X13, X20, X12);
    asm.float_load(16, elem, Place::At(X13));

    asm.mov(X0, X21);
    asm.add(X8, X26, X12);
    asm.load(X9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.mov(X10, X27);
    asm.mov(X11, X28);

    let k1_1s = asm.label();
    asm.bind(k1_1s);
    asm.float_load(0, elem, Place::At(X8));
    asm.float_load(2, elem, Place::At(X0));
    asm.float_fused(Fused::MulAdd, elem, 16, 2, 0, 16);
    asm.add(X0, X0, X9);
    asm.add(X8, X8, X10);
    asm.subs_imm(X11, X11, 1);
    asm.cond(NE, k1_1s);

    asm.float_store(Place::At(X13), 16, elem);
    asm.add_or_sub_imm(false, X24, X24, 1);
    asm.branch(j1_1s_loop);

    asm.bind(i1_next);
    asm.add_or_sub_imm(false, X19, X19, 1);
    asm.store(Place::Frame(S_I), X19, 8);
    asm.branch(i1_loop);

    // Next kc tile
    asm.bind(kc_next);
    asm.load(X9, 8, false, Place::Frame(S_KC));
    asm.add_or_sub_imm(false, X9, X9, kc_tile);
    asm.store(Place::Frame(S_KC), X9, 8);
    asm.branch(kc_loop);

    // Next jc tile
    asm.bind(jc_next);
    asm.load(X9, 8, false, Place::Frame(S_JC));
    asm.add_or_sub_imm(false, X9, X9, GEMM_NC);
    asm.store(Place::Frame(S_JC), X9, 8);
    asm.branch(jc_loop);

    // Epilogue
    asm.bind(epilogue);
    for (idx, &r) in saved_regs.iter().enumerate() {
        asm.load(r, 8, false, Place::Frame(SAVE_BASE + (idx as u32) * 8));
    }
    asm.release_stack(FRAME_BYTES);
    asm.ret();

    if let Some(entry) = sme_entry {
        asm.bind(entry);
        super::sme::emit_sme_gemm_rows::<S>(asm, double);
        return FRAME_BYTES.max(super::sme::SME_FRAME_BYTES);
    }

    FRAME_BYTES
}
