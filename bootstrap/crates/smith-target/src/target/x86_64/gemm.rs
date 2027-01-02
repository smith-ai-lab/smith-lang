//! Hand-crafted 256-bit AVX2 + FMA cache-tiled register-blocked GEMM
//! microkernels for `<gemm_f32_rows>` (6×16) and `<gemm_f64_rows>` (6×8).
//!
//! Every x86-64 executable checks `x86-64-v3` (AVX2 + FMA + OS XCR0 AVX)
//! once before `main` in `level::check`, so 256-bit `ymm` and `vfmadd231`
//! instructions are always available here.
//!
//! Calling convention (Smith internal x86-64 ABI):
//! - `RDI`: `start: u64` (first output row, inclusive)
//! - `RSI`: `end: u64`   (last output row, exclusive)
//! - `R8`:  `ctx: Address` (64-byte struct:
//!   `[c_ptr, a_ptr, b_ptr, m, n, k, a_trans, b_trans]`)
//! - Preserves callee-saved GP registers (`RBX, RBP, R12, R13, R14, R15`).
//! - All `ymm0..ymm15` are caller-saved; emits `vzeroupper` before `ret`.

use super::{
    AE, Asm, B, NE, Place, R8, R9, R10, R11, R12, R13, R14, R15, RAX, RBP, RBX, RCX, RDI, RDX, RSI,
    Reg, System, Z,
};

const GEMM_NC: u32 = 64;
const GEMM_KC_F32: u32 = 64;
const GEMM_KC_F64: u32 = 32;

// Stack frame layout (total 16648 bytes; 16-byte aligned after call's 8-byte ret addr).
const SAVE_RBX: u32 = 0;
const SAVE_RBP: u32 = 8;
const SAVE_R12: u32 = 16;
const SAVE_R13: u32 = 24;
const SAVE_R14: u32 = 32;
const SAVE_R15: u32 = 40;

const S_C_PTR: u32 = 48;
const S_A_PTR: u32 = 56;
const S_B_PTR: u32 = 64;
const S_N: u32 = 80;
const S_K: u32 = 88;
const S_B_TRANS: u32 = 104;
const S_START: u32 = 112;
const S_END: u32 = 120;
const S_C_ROW_BYTES: u32 = 128;
const S_A_ROW_STRIDE: u32 = 136;
const S_A_K_STRIDE: u32 = 144;
const S_B_K_BYTES: u32 = 152;
const S_JC: u32 = 160;
const S_J_END: u32 = 168;
const S_N_LEN: u32 = 176;
const S_KC: u32 = 184;
const S_K_LEN: u32 = 200;
const S_B_TILE_PTR: u32 = 208;
const S_B_TILE_STRIDE: u32 = 216;
const S_I: u32 = 224;
const S_A_ROW_STRIDE_3: u32 = 240;

const B_PACK_OFF: u32 = 256;
const B_PACK_BYTES: u32 = 16_384; // 64*64*4 (f32) or 64*32*8 (f64)
const FRAME_BYTES: u32 = B_PACK_OFF + B_PACK_BYTES + 8;

impl Asm {
    #[allow(clippy::too_many_arguments)]
    fn vex3_mem(
        &mut self,
        l: bool,
        pp: u8,
        mmmmm: u8,
        w: bool,
        opcode: u8,
        reg: Reg,
        vvvv: Reg,
        place: Place,
    ) {
        let xb = Self::rex_xb(place);
        let r = !(reg.0 >> 3) & 1;
        let x = !((xb >> 1) & 1) & 1;
        let b = !(xb & 1) & 1;
        self.writing(None, |a| {
            a.bytes(&[
                0xc4,
                (r << 7) | (x << 6) | (b << 5) | (mmmmm & 0x1f),
                (u8::from(w) << 7) | ((!vvvv.0 & 0xf) << 3) | (u8::from(l) << 2) | (pp & 3),
                opcode,
            ]);
            a.place(reg, place);
        });
    }

    #[allow(clippy::too_many_arguments)]
    fn vex3_rr(
        &mut self,
        l: bool,
        pp: u8,
        mmmmm: u8,
        w: bool,
        opcode: u8,
        reg: Reg,
        vvvv: Reg,
        rm: Reg,
    ) {
        let r = !(reg.0 >> 3) & 1;
        let b = !(rm.0 >> 3) & 1;
        self.writing(None, |a| {
            a.bytes(&[
                0xc4,
                (r << 7) | 0x40 | (b << 5) | (mmmmm & 0x1f),
                (u8::from(w) << 7) | ((!vvvv.0 & 0xf) << 3) | (u8::from(l) << 2) | (pp & 3),
                opcode,
                Self::modrm(reg, rm),
            ]);
        });
    }

    /// `vmovups/vmovupd ymm_d, [place]` (256-bit unaligned load).
    fn vmovu_load(&mut self, double: bool, rd: Reg, from: Place) {
        let pp = u8::from(double);
        self.vex3_mem(true, pp, 1, false, 0x10, rd, Reg(0), from);
    }

    /// `vmovups/vmovupd [place], ymm_s` (256-bit unaligned store).
    fn vmovu_store(&mut self, double: bool, to: Place, rs: Reg) {
        let pp = u8::from(double);
        self.vex3_mem(true, pp, 1, false, 0x11, rs, Reg(0), to);
    }

    /// `vmovss/vmovsd xmm_d, [place]` (scalar VEX load, avoids AVX-SSE penalty).
    fn vmovs_load(&mut self, double: bool, rd: Reg, from: Place) {
        let pp = if double { 3 } else { 2 };
        self.vex3_mem(false, pp, 1, false, 0x10, rd, Reg(0), from);
    }

    /// `vmovss/vmovsd [place], xmm_s` (scalar VEX store).
    fn vmovs_store(&mut self, double: bool, to: Place, rs: Reg) {
        let pp = if double { 3 } else { 2 };
        self.vex3_mem(false, pp, 1, false, 0x11, rs, Reg(0), to);
    }

    /// `vbroadcastss/vbroadcastsd ymm_d, [place]`.
    fn vbroadcast(&mut self, double: bool, rd: Reg, from: Place) {
        let opcode = if double { 0x19 } else { 0x18 };
        self.vex3_mem(true, 1, 2, false, opcode, rd, Reg(0), from);
    }

    /// `vfmadd231ps/vfmadd231pd ymm_d, ymm_a, ymm_b`: `rd = ra * rb + rd`.
    fn vfmadd231_vec(&mut self, double: bool, rd: Reg, ra: Reg, rb: Reg) {
        self.vex3_rr(true, 1, 2, double, 0xb8, rd, ra, rb);
    }

    /// `vfmadd231ss/vfmadd231sd xmm_d, xmm_a, xmm_b`: `rd = ra * rb + rd`.
    fn vfmadd231_scalar(&mut self, double: bool, rd: Reg, ra: Reg, rb: Reg) {
        self.vex3_rr(false, 1, 2, double, 0xb9, rd, ra, rb);
    }

    /// `vxorps ymm_d, ymm_d, ymm_d` (zeros the entire 256-bit register).
    fn vzero_ymm(&mut self, rd: Reg) {
        self.vex3_rr(true, 0, 1, false, 0x57, rd, rd, rd);
    }

    /// `vzeroupper` (clears upper 128 bits of all ymm registers before returning).
    fn vzeroupper(&mut self) {
        self.writing(None, |a| a.bytes(&[0xc5, 0xf8, 0x77]));
    }

    /// `add r64, imm32` (sign-extended).
    fn add_imm32(&mut self, r: Reg, imm: i32) {
        self.writing(Some(r), |a| {
            a.bytes(&[0x48 | (r.0 >> 3), 0x81, 0xc0 | (r.0 & 7)]);
            a.bytes(&imm.to_le_bytes());
        });
    }

    /// `sub r64, imm8` (sets flags).
    fn sub_imm8(&mut self, r: Reg, imm: i8) {
        self.writing(Some(r), |a| {
            a.bytes(&[0x48 | (r.0 >> 3), 0x83, 0xe8 | (r.0 & 7), imm as u8]);
        });
    }

    /// `add r64, imm8`.
    fn add_imm8(&mut self, r: Reg, imm: i8) {
        self.writing(Some(r), |a| {
            a.bytes(&[0x48 | (r.0 >> 3), 0x83, 0xc0 | (r.0 & 7), imm as u8]);
        });
    }

    /// `shl r64, imm8`.
    fn shl_imm8(&mut self, r: Reg, count: u8) {
        self.writing(Some(r), |a| {
            a.bytes(&[0x48 | (r.0 >> 3), 0xc1, 0xe0 | (r.0 & 7), count]);
        });
    }

    /// `lea rd, [rsp + disp32]`.
    fn lea_frame(&mut self, rd: Reg, disp: u32) {
        self.writing(Some(rd), |a| {
            a.bytes(&[0x48 | ((rd.0 >> 3) << 2), 0x8d]);
            a.place(rd, Place::Frame(disp));
        });
    }
}

/// Emits the complete AVX2 + FMA cache-tiled GEMM row-slice function.
/// Returns the stack frame size (`FRAME_BYTES`).
pub(super) fn emit_gemm_rows<S: System>(asm: &mut Asm, double: bool) -> u32 {
    let elem: u32 = if double { 8 } else { 4 };
    let elem_shift: u8 = if double { 3 } else { 2 };
    let lanes: u32 = if double { 4 } else { 8 };
    let two_lanes: u32 = lanes * 2;
    let kc_tile: u32 = if double { GEMM_KC_F64 } else { GEMM_KC_F32 };

    // Allocate stack frame (probed on Windows).
    if S::STACK_BY_PAGE {
        asm.reserve_stack_by_page(FRAME_BYTES);
    } else {
        asm.reserve_stack(FRAME_BYTES);
    }

    // Save callee-saved GP registers.
    for (off, r) in [
        (SAVE_RBX, RBX),
        (SAVE_RBP, RBP),
        (SAVE_R12, R12),
        (SAVE_R13, R13),
        (SAVE_R14, R14),
        (SAVE_R15, R15),
    ] {
        asm.store(Place::Frame(off), r, 8);
    }

    let epilogue = asm.label();

    // Quick exit if start >= end.
    asm.cmp(RDI, RSI);
    asm.jcc(AE, epilogue);

    asm.store(Place::Frame(S_START), RDI, 8);
    asm.store(Place::Frame(S_END), RSI, 8);

    // Load ctx fields from R8: [c_ptr, a_ptr, b_ptr, m, n, k, a_trans, b_trans].
    asm.load(RAX, 8, false, Place::At(R8)); // c_ptr
    asm.store(Place::Frame(S_C_PTR), RAX, 8);
    asm.load(RCX, 8, false, Place::Displaced { base: R8, disp: 8 }); // a_ptr
    asm.store(Place::Frame(S_A_PTR), RCX, 8);
    asm.load(RDX, 8, false, Place::Displaced { base: R8, disp: 16 }); // b_ptr
    asm.store(Place::Frame(S_B_PTR), RDX, 8);
    asm.load(RBX, 8, false, Place::Displaced { base: R8, disp: 24 }); // m
    asm.load(RBP, 8, false, Place::Displaced { base: R8, disp: 32 }); // n
    asm.store(Place::Frame(S_N), RBP, 8);
    asm.load(R9, 8, false, Place::Displaced { base: R8, disp: 40 }); // k
    asm.store(Place::Frame(S_K), R9, 8);
    asm.load(R10, 8, false, Place::Displaced { base: R8, disp: 48 }); // a_trans
    asm.load(R11, 8, false, Place::Displaced { base: R8, disp: 56 }); // b_trans
    asm.store(Place::Frame(S_B_TRANS), R11, 8);

    // If n == 0, nothing to do.
    asm.test(RBP);
    asm.jcc(Z, epilogue);

    // c_row_bytes = n * elem
    asm.mov(R12, RBP);
    asm.shl_imm8(R12, elem_shift);
    asm.store(Place::Frame(S_C_ROW_BYTES), R12, 8);

    // b_k_bytes = k * elem
    asm.mov(R13, R9);
    asm.shl_imm8(R13, elem_shift);
    asm.store(Place::Frame(S_B_K_BYTES), R13, 8);

    // m_bytes = m * elem
    asm.mov(R14, RBX);
    asm.shl_imm8(R14, elem_shift);

    // Compute a_row_stride and a_k_stride based on a_trans (R10).
    let a_is_trans = asm.label();
    let a_strides_done = asm.label();
    asm.test(R10);
    asm.jcc(NE, a_is_trans);
    // a_trans == 0: a_row_stride = k * elem (R13), a_k_stride = elem
    asm.store(Place::Frame(S_A_ROW_STRIDE), R13, 8);
    asm.mov32(R15, elem);
    asm.store(Place::Frame(S_A_K_STRIDE), R15, 8);
    asm.mov(R15, R13);
    asm.jmp(a_strides_done);

    asm.bind(a_is_trans);
    // a_trans != 0: a_row_stride = elem, a_k_stride = m * elem (R14)
    asm.mov32(R15, elem);
    asm.store(Place::Frame(S_A_ROW_STRIDE), R15, 8);
    asm.store(Place::Frame(S_A_K_STRIDE), R14, 8);

    asm.bind(a_strides_done);
    // a_row_stride_3 = 3 * a_row_stride (R15 holds a_row_stride)
    asm.mov(R14, R15);
    asm.add(R14, R15);
    asm.add(R14, R15);
    asm.store(Place::Frame(S_A_ROW_STRIDE_3), R14, 8);

    // =========================================================================
    // 1. Zero-initialize C[start..end, 0..n] using 256-bit vmovups/vmovupd.
    //    RDI = start, RSI = end, RAX = c_ptr, R12 = c_row_bytes.
    // =========================================================================
    asm.vzero_ymm(Reg(0));
    asm.mov(RCX, RSI);
    asm.sub(RCX, RDI); // row count = end - start
    asm.mov(RDX, RDI);
    asm.imul(RDX, R12);
    asm.add(RAX, RDX); // row ptr = c_ptr + start * c_row_bytes

    let z_row_loop = asm.label();
    let z_vec_loop = asm.label();
    let z_rem_loop = asm.label();
    let z_row_next = asm.label();

    asm.bind(z_row_loop);
    asm.mov(RDI, RAX); // cur ptr
    asm.mov(RSI, R12); // rem bytes

    asm.bind(z_vec_loop);
    asm.cmp_imm8(RSI, 32);
    asm.jcc(B, z_rem_loop);
    asm.vmovu_store(double, Place::At(RDI), Reg(0));
    asm.add_imm8(RDI, 32);
    asm.sub_imm8(RSI, 32);
    asm.jmp(z_vec_loop);

    asm.bind(z_rem_loop);
    asm.test(RSI);
    asm.jcc(Z, z_row_next);
    asm.vmovs_store(double, Place::At(RDI), Reg(0));
    asm.add_imm8(RDI, elem as i8);
    asm.sub_imm8(RSI, elem as i8);
    asm.jmp(z_rem_loop);

    asm.bind(z_row_next);
    asm.add(RAX, R12);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, z_row_loop);

    // If k == 0, C is already zeroed; return.
    asm.load(RAX, 8, false, Place::Frame(S_K));
    asm.test(RAX);
    asm.jcc(Z, epilogue);

    // =========================================================================
    // 2. Cache-tiled loops: jc (NC=64) -> kc (KC=64/32) -> i6/i1 -> j
    // =========================================================================
    let jc_loop = asm.label();
    let kc_loop = asm.label();
    let kc_next = asm.label();
    let jc_next = asm.label();

    asm.mov32(RAX, 0);
    asm.store(Place::Frame(S_JC), RAX, 8);

    asm.bind(jc_loop);
    asm.load(RAX, 8, false, Place::Frame(S_JC));
    asm.load(RCX, 8, false, Place::Frame(S_N));
    asm.cmp(RAX, RCX);
    asm.jcc(AE, epilogue);

    // j_end = min(jc + NC, n), n_len = j_end - jc
    asm.mov(RDX, RAX);
    asm.add_imm32(RDX, GEMM_NC as i32);
    asm.cmp(RDX, RCX);
    asm.cmova(RDX, RCX);
    asm.store(Place::Frame(S_J_END), RDX, 8);
    asm.sub(RDX, RAX);
    asm.store(Place::Frame(S_N_LEN), RDX, 8);

    // kc = 0
    asm.mov32(RAX, 0);
    asm.store(Place::Frame(S_KC), RAX, 8);

    asm.bind(kc_loop);
    asm.load(RAX, 8, false, Place::Frame(S_KC));
    asm.load(RCX, 8, false, Place::Frame(S_K));
    asm.cmp(RAX, RCX);
    asm.jcc(AE, jc_next);

    // k_end = min(kc + KC, k), k_len = k_end - kc
    asm.mov(RDX, RAX);
    asm.add_imm32(RDX, kc_tile as i32);
    asm.cmp(RDX, RCX);
    asm.cmova(RDX, RCX);
    asm.sub(RDX, RAX);
    asm.store(Place::Frame(S_K_LEN), RDX, 8);

    // Set up b_tile_ptr and b_tile_stride (pack B tile into stack buffer if b_trans != 0).
    let b_pack_path = asm.label();
    let b_tile_ready = asm.label();
    asm.load(R8, 8, false, Place::Frame(S_B_TRANS));
    asm.test(R8);
    asm.jcc(NE, b_pack_path);

    // b_trans == 0: b_tile_ptr = b_ptr + kc * c_row_bytes + jc * elem, stride = c_row_bytes.
    asm.load(R9, 8, false, Place::Frame(S_C_ROW_BYTES));
    asm.imul(RAX, R9); // kc * c_row_bytes
    asm.load(R10, 8, false, Place::Frame(S_JC));
    asm.shl_imm8(R10, elem_shift);
    asm.add(RAX, R10);
    asm.load(R11, 8, false, Place::Frame(S_B_PTR));
    asm.add(RAX, R11);
    asm.store(Place::Frame(S_B_TILE_PTR), RAX, 8);
    asm.store(Place::Frame(S_B_TILE_STRIDE), R9, 8);
    asm.jmp(b_tile_ready);

    // b_trans != 0: transpose-pack B[jc..j_end, kc..k_end] -> b_pack[0..k_len, 0..n_len].
    asm.bind(b_pack_path);
    asm.lea_frame(R8, B_PACK_OFF); // b_pack base
    asm.store(Place::Frame(S_B_TILE_PTR), R8, 8);
    asm.load(R9, 8, false, Place::Frame(S_N_LEN));
    asm.mov(R10, R9);
    asm.shl_imm8(R10, elem_shift); // b_tile_stride = n_len * elem
    asm.store(Place::Frame(S_B_TILE_STRIDE), R10, 8);

    // src_base = b_ptr + jc * b_k_bytes + kc * elem
    asm.load(R11, 8, false, Place::Frame(S_B_K_BYTES));
    asm.load(R12, 8, false, Place::Frame(S_JC));
    asm.imul(R12, R11);
    asm.load(R13, 8, false, Place::Frame(S_KC));
    asm.shl_imm8(R13, elem_shift);
    asm.add(R12, R13);
    asm.load(R14, 8, false, Place::Frame(S_B_PTR));
    asm.add(R12, R14); // src_row = &B[jc, kc]

    // Outer loop: jj in 0..n_len (R9 = remaining cols, R8 = dst_col, R12 = src_row)
    let pack_j_loop = asm.label();
    let pack_k_loop = asm.label();
    asm.load(R15, 8, false, Place::Frame(S_K_LEN)); // k_len
    asm.bind(pack_j_loop);
    asm.mov(RDI, R12); // src
    asm.mov(RSI, R8); // dst
    asm.mov(RCX, R15); // k_len
    asm.bind(pack_k_loop);
    asm.load(RAX, elem, false, Place::At(RDI));
    asm.store(Place::At(RSI), RAX, elem);
    asm.add_imm8(RDI, elem as i8);
    asm.add(RSI, R10);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, pack_k_loop);
    asm.add(R12, R11); // next row of B (b_k_bytes)
    asm.add_imm8(R8, elem as i8); // next col of b_pack
    asm.sub_imm8(R9, 1);
    asm.jcc(NE, pack_j_loop);

    asm.bind(b_tile_ready);

    // =========================================================================
    // 3. Row loop: 6 rows at a time (i6), then 1 row at a time (i1).
    // =========================================================================
    asm.load(RAX, 8, false, Place::Frame(S_START));
    asm.store(Place::Frame(S_I), RAX, 8);

    let i6_loop = asm.label();
    let i1_loop = asm.label();

    asm.bind(i6_loop);
    asm.load(RAX, 8, false, Place::Frame(S_I));
    asm.mov(RCX, RAX);
    asm.add_imm8(RCX, 6);
    asm.load(RDX, 8, false, Place::Frame(S_END));
    asm.cmp(RCX, RDX);
    asm.jcc(super::A, i1_loop); // if i + 6 > end -> 1-row tail

    // Compute R13 = c_base = c_ptr + i * c_row_bytes + jc * elem
    asm.mov(R13, RAX);
    asm.load(R12, 8, false, Place::Frame(S_C_ROW_BYTES));
    asm.imul(R13, R12);
    asm.load(R8, 8, false, Place::Frame(S_JC));
    asm.shl_imm8(R8, elem_shift);
    asm.add(R13, R8);
    asm.load(R9, 8, false, Place::Frame(S_C_PTR));
    asm.add(R13, R9);

    // Compute R14 = a_base = a_ptr + i * a_row_stride + kc * a_k_stride
    asm.mov(R14, RAX);
    asm.load(R10, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.imul(R14, R10);
    asm.load(R8, 8, false, Place::Frame(S_KC));
    asm.load(R9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.imul(R8, R9);
    asm.add(R14, R8);
    asm.load(R11, 8, false, Place::Frame(S_A_PTR));
    asm.add(R14, R11);

    // R15 = j_rel = 0, RBP = n_len
    asm.mov32(R15, 0);
    asm.load(RBP, 8, false, Place::Frame(S_N_LEN));

    // --- 6×(2*lanes) AVX2+FMA microkernel ---
    let j6_2v_loop = asm.label();
    let j6_1v_check = asm.label();
    let j6_1s_loop = asm.label();
    let i6_next = asm.label();

    asm.bind(j6_2v_loop);
    asm.mov(RAX, R15);
    asm.add_imm8(RAX, two_lanes as i8);
    asm.cmp(RAX, RBP);
    asm.jcc(super::A, j6_1v_check);

    // Load 12 ymm accumulators (6 rows × 2 ymm) from C.
    asm.mov(RDX, R15);
    asm.shl_imm8(RDX, elem_shift); // j_bytes
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.load(RCX, 8, false, Place::Frame(S_C_ROW_BYTES));
    for row in 0..6u8 {
        if row > 0 {
            asm.add(RAX, RCX);
        }
        asm.vmovu_load(double, Reg(row * 2), Place::At(RAX));
        asm.vmovu_load(
            double,
            Reg(row * 2 + 1),
            Place::Displaced {
                base: RAX,
                disp: 32,
            },
        );
    }

    // Inner k loop: RDI=pa0, RSI=pa3, RBX=pb, R10=a_row_stride, R8=a_k_stride, R9=b_tile_stride, RCX=k_len.
    asm.mov(RDI, R14);
    asm.mov(RSI, R14);
    asm.load(RAX, 8, false, Place::Frame(S_A_ROW_STRIDE_3));
    asm.add(RSI, RAX);
    asm.load(RBX, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.add(RBX, RDX);
    asm.load(R10, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.load(R8, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.load(R9, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(RCX, 8, false, Place::Frame(S_K_LEN));

    let k6_2v = asm.label();
    asm.bind(k6_2v);
    asm.vmovu_load(double, Reg(12), Place::At(RBX));
    asm.vmovu_load(
        double,
        Reg(13),
        Place::Displaced {
            base: RBX,
            disp: 32,
        },
    );

    // Row 0
    asm.vbroadcast(double, Reg(14), Place::At(RDI));
    asm.vfmadd231_vec(double, Reg(0), Reg(14), Reg(12));
    asm.vfmadd231_vec(double, Reg(1), Reg(14), Reg(13));
    // Row 1
    asm.vbroadcast(
        double,
        Reg(15),
        Place::Indexed {
            base: RDI,
            index: R10,
            scale: 1,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(2), Reg(15), Reg(12));
    asm.vfmadd231_vec(double, Reg(3), Reg(15), Reg(13));
    // Row 2
    asm.vbroadcast(
        double,
        Reg(14),
        Place::Indexed {
            base: RDI,
            index: R10,
            scale: 2,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(4), Reg(14), Reg(12));
    asm.vfmadd231_vec(double, Reg(5), Reg(14), Reg(13));
    // Row 3
    asm.vbroadcast(double, Reg(15), Place::At(RSI));
    asm.vfmadd231_vec(double, Reg(6), Reg(15), Reg(12));
    asm.vfmadd231_vec(double, Reg(7), Reg(15), Reg(13));
    // Row 4
    asm.vbroadcast(
        double,
        Reg(14),
        Place::Indexed {
            base: RSI,
            index: R10,
            scale: 1,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(8), Reg(14), Reg(12));
    asm.vfmadd231_vec(double, Reg(9), Reg(14), Reg(13));
    // Row 5
    asm.vbroadcast(
        double,
        Reg(15),
        Place::Indexed {
            base: RSI,
            index: R10,
            scale: 2,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(10), Reg(15), Reg(12));
    asm.vfmadd231_vec(double, Reg(11), Reg(15), Reg(13));

    asm.add(RDI, R8);
    asm.add(RSI, R8);
    asm.add(RBX, R9);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, k6_2v);

    // Store 12 ymm accumulators back to C.
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.load(RCX, 8, false, Place::Frame(S_C_ROW_BYTES));
    for row in 0..6u8 {
        if row > 0 {
            asm.add(RAX, RCX);
        }
        asm.vmovu_store(double, Place::At(RAX), Reg(row * 2));
        asm.vmovu_store(
            double,
            Place::Displaced {
                base: RAX,
                disp: 32,
            },
            Reg(row * 2 + 1),
        );
    }

    asm.add_imm8(R15, two_lanes as i8);
    asm.jmp(j6_2v_loop);

    // --- 6×(1*lanes) tail ---
    asm.bind(j6_1v_check);
    asm.mov(RAX, R15);
    asm.add_imm8(RAX, lanes as i8);
    asm.cmp(RAX, RBP);
    asm.jcc(super::A, j6_1s_loop);

    asm.mov(RDX, R15);
    asm.shl_imm8(RDX, elem_shift);
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.load(RCX, 8, false, Place::Frame(S_C_ROW_BYTES));
    for row in 0..6u8 {
        if row > 0 {
            asm.add(RAX, RCX);
        }
        asm.vmovu_load(double, Reg(row), Place::At(RAX));
    }

    asm.mov(RDI, R14);
    asm.mov(RSI, R14);
    asm.load(RAX, 8, false, Place::Frame(S_A_ROW_STRIDE_3));
    asm.add(RSI, RAX);
    asm.load(RBX, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.add(RBX, RDX);
    asm.load(R10, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.load(R8, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.load(R9, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(RCX, 8, false, Place::Frame(S_K_LEN));

    let k6_1v = asm.label();
    asm.bind(k6_1v);
    asm.vmovu_load(double, Reg(12), Place::At(RBX));
    asm.vbroadcast(double, Reg(14), Place::At(RDI));
    asm.vfmadd231_vec(double, Reg(0), Reg(14), Reg(12));
    asm.vbroadcast(
        double,
        Reg(15),
        Place::Indexed {
            base: RDI,
            index: R10,
            scale: 1,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(1), Reg(15), Reg(12));
    asm.vbroadcast(
        double,
        Reg(14),
        Place::Indexed {
            base: RDI,
            index: R10,
            scale: 2,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(2), Reg(14), Reg(12));
    asm.vbroadcast(double, Reg(15), Place::At(RSI));
    asm.vfmadd231_vec(double, Reg(3), Reg(15), Reg(12));
    asm.vbroadcast(
        double,
        Reg(14),
        Place::Indexed {
            base: RSI,
            index: R10,
            scale: 1,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(4), Reg(14), Reg(12));
    asm.vbroadcast(
        double,
        Reg(15),
        Place::Indexed {
            base: RSI,
            index: R10,
            scale: 2,
            disp: 0,
        },
    );
    asm.vfmadd231_vec(double, Reg(5), Reg(15), Reg(12));

    asm.add(RDI, R8);
    asm.add(RSI, R8);
    asm.add(RBX, R9);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, k6_1v);

    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.load(RCX, 8, false, Place::Frame(S_C_ROW_BYTES));
    for row in 0..6u8 {
        if row > 0 {
            asm.add(RAX, RCX);
        }
        asm.vmovu_store(double, Place::At(RAX), Reg(row));
    }
    asm.add_imm8(R15, lanes as i8);

    // --- 6×1 scalar tail ---
    asm.bind(j6_1s_loop);
    asm.cmp(R15, RBP);
    asm.jcc(AE, i6_next);

    asm.mov(RDX, R15);
    asm.shl_imm8(RDX, elem_shift);
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.load(RCX, 8, false, Place::Frame(S_C_ROW_BYTES));
    for row in 0..6u8 {
        if row > 0 {
            asm.add(RAX, RCX);
        }
        asm.vmovs_load(double, Reg(row), Place::At(RAX));
    }

    asm.mov(RDI, R14);
    asm.mov(RSI, R14);
    asm.load(RAX, 8, false, Place::Frame(S_A_ROW_STRIDE_3));
    asm.add(RSI, RAX);
    asm.load(RBX, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.add(RBX, RDX);
    asm.load(R10, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.load(R8, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.load(R9, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(RCX, 8, false, Place::Frame(S_K_LEN));

    let k6_1s = asm.label();
    asm.bind(k6_1s);
    asm.vmovs_load(double, Reg(12), Place::At(RBX));
    asm.vmovs_load(double, Reg(14), Place::At(RDI));
    asm.vfmadd231_scalar(double, Reg(0), Reg(14), Reg(12));
    asm.vmovs_load(
        double,
        Reg(15),
        Place::Indexed {
            base: RDI,
            index: R10,
            scale: 1,
            disp: 0,
        },
    );
    asm.vfmadd231_scalar(double, Reg(1), Reg(15), Reg(12));
    asm.vmovs_load(
        double,
        Reg(14),
        Place::Indexed {
            base: RDI,
            index: R10,
            scale: 2,
            disp: 0,
        },
    );
    asm.vfmadd231_scalar(double, Reg(2), Reg(14), Reg(12));
    asm.vmovs_load(double, Reg(15), Place::At(RSI));
    asm.vfmadd231_scalar(double, Reg(3), Reg(15), Reg(12));
    asm.vmovs_load(
        double,
        Reg(14),
        Place::Indexed {
            base: RSI,
            index: R10,
            scale: 1,
            disp: 0,
        },
    );
    asm.vfmadd231_scalar(double, Reg(4), Reg(14), Reg(12));
    asm.vmovs_load(
        double,
        Reg(15),
        Place::Indexed {
            base: RSI,
            index: R10,
            scale: 2,
            disp: 0,
        },
    );
    asm.vfmadd231_scalar(double, Reg(5), Reg(15), Reg(12));

    asm.add(RDI, R8);
    asm.add(RSI, R8);
    asm.add(RBX, R9);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, k6_1s);

    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.load(RCX, 8, false, Place::Frame(S_C_ROW_BYTES));
    for row in 0..6u8 {
        if row > 0 {
            asm.add(RAX, RCX);
        }
        asm.vmovs_store(double, Place::At(RAX), Reg(row));
    }

    asm.add_imm8(R15, 1);
    asm.jmp(j6_1s_loop);

    asm.bind(i6_next);
    asm.load(RAX, 8, false, Place::Frame(S_I));
    asm.add_imm8(RAX, 6);
    asm.store(Place::Frame(S_I), RAX, 8);
    asm.jmp(i6_loop);

    // =========================================================================
    // 4. 1-row tail: while i < end
    // =========================================================================
    asm.bind(i1_loop);
    asm.load(RAX, 8, false, Place::Frame(S_I));
    asm.load(RDX, 8, false, Place::Frame(S_END));
    asm.cmp(RAX, RDX);
    asm.jcc(AE, kc_next);

    // R13 = c_base = c_ptr + i * c_row_bytes + jc * elem
    asm.mov(R13, RAX);
    asm.load(R12, 8, false, Place::Frame(S_C_ROW_BYTES));
    asm.imul(R13, R12);
    asm.load(R8, 8, false, Place::Frame(S_JC));
    asm.shl_imm8(R8, elem_shift);
    asm.add(R13, R8);
    asm.load(R9, 8, false, Place::Frame(S_C_PTR));
    asm.add(R13, R9);

    // R14 = a_base = a_ptr + i * a_row_stride + kc * a_k_stride
    asm.mov(R14, RAX);
    asm.load(R10, 8, false, Place::Frame(S_A_ROW_STRIDE));
    asm.imul(R14, R10);
    asm.load(R8, 8, false, Place::Frame(S_KC));
    asm.load(R9, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.imul(R8, R9);
    asm.add(R14, R8);
    asm.load(R11, 8, false, Place::Frame(S_A_PTR));
    asm.add(R14, R11);

    asm.mov32(R15, 0);
    asm.load(RBP, 8, false, Place::Frame(S_N_LEN));

    // --- 1×(2*lanes) ---
    let j1_2v_loop = asm.label();
    let j1_1v_check = asm.label();
    let j1_1s_loop = asm.label();
    let i1_next = asm.label();

    asm.bind(j1_2v_loop);
    asm.mov(RAX, R15);
    asm.add_imm8(RAX, two_lanes as i8);
    asm.cmp(RAX, RBP);
    asm.jcc(super::A, j1_1v_check);

    asm.mov(RDX, R15);
    asm.shl_imm8(RDX, elem_shift);
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.vmovu_load(double, Reg(0), Place::At(RAX));
    asm.vmovu_load(
        double,
        Reg(1),
        Place::Displaced {
            base: RAX,
            disp: 32,
        },
    );

    asm.mov(RDI, R14);
    asm.load(RBX, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.add(RBX, RDX);
    asm.load(R8, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.load(R9, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(RCX, 8, false, Place::Frame(S_K_LEN));

    let k1_2v = asm.label();
    asm.bind(k1_2v);
    asm.vmovu_load(double, Reg(12), Place::At(RBX));
    asm.vmovu_load(
        double,
        Reg(13),
        Place::Displaced {
            base: RBX,
            disp: 32,
        },
    );
    asm.vbroadcast(double, Reg(14), Place::At(RDI));
    asm.vfmadd231_vec(double, Reg(0), Reg(14), Reg(12));
    asm.vfmadd231_vec(double, Reg(1), Reg(14), Reg(13));
    asm.add(RDI, R8);
    asm.add(RBX, R9);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, k1_2v);

    asm.vmovu_store(double, Place::At(RAX), Reg(0));
    asm.vmovu_store(
        double,
        Place::Displaced {
            base: RAX,
            disp: 32,
        },
        Reg(1),
    );
    asm.add_imm8(R15, two_lanes as i8);
    asm.jmp(j1_2v_loop);

    // --- 1×(1*lanes) ---
    asm.bind(j1_1v_check);
    asm.mov(RAX, R15);
    asm.add_imm8(RAX, lanes as i8);
    asm.cmp(RAX, RBP);
    asm.jcc(super::A, j1_1s_loop);

    asm.mov(RDX, R15);
    asm.shl_imm8(RDX, elem_shift);
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.vmovu_load(double, Reg(0), Place::At(RAX));

    asm.mov(RDI, R14);
    asm.load(RBX, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.add(RBX, RDX);
    asm.load(R8, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.load(R9, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(RCX, 8, false, Place::Frame(S_K_LEN));

    let k1_1v = asm.label();
    asm.bind(k1_1v);
    asm.vmovu_load(double, Reg(12), Place::At(RBX));
    asm.vbroadcast(double, Reg(14), Place::At(RDI));
    asm.vfmadd231_vec(double, Reg(0), Reg(14), Reg(12));
    asm.add(RDI, R8);
    asm.add(RBX, R9);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, k1_1v);

    asm.vmovu_store(double, Place::At(RAX), Reg(0));
    asm.add_imm8(R15, lanes as i8);

    // --- 1×1 scalar ---
    asm.bind(j1_1s_loop);
    asm.cmp(R15, RBP);
    asm.jcc(AE, i1_next);

    asm.mov(RDX, R15);
    asm.shl_imm8(RDX, elem_shift);
    asm.mov(RAX, R13);
    asm.add(RAX, RDX);
    asm.vmovs_load(double, Reg(0), Place::At(RAX));

    asm.mov(RDI, R14);
    asm.load(RBX, 8, false, Place::Frame(S_B_TILE_PTR));
    asm.add(RBX, RDX);
    asm.load(R8, 8, false, Place::Frame(S_A_K_STRIDE));
    asm.load(R9, 8, false, Place::Frame(S_B_TILE_STRIDE));
    asm.load(RCX, 8, false, Place::Frame(S_K_LEN));

    let k1_1s = asm.label();
    asm.bind(k1_1s);
    asm.vmovs_load(double, Reg(12), Place::At(RBX));
    asm.vmovs_load(double, Reg(14), Place::At(RDI));
    asm.vfmadd231_scalar(double, Reg(0), Reg(14), Reg(12));
    asm.add(RDI, R8);
    asm.add(RBX, R9);
    asm.sub_imm8(RCX, 1);
    asm.jcc(NE, k1_1s);

    asm.vmovs_store(double, Place::At(RAX), Reg(0));
    asm.add_imm8(R15, 1);
    asm.jmp(j1_1s_loop);

    asm.bind(i1_next);
    asm.load(RAX, 8, false, Place::Frame(S_I));
    asm.add_imm8(RAX, 1);
    asm.store(Place::Frame(S_I), RAX, 8);
    asm.jmp(i1_loop);

    // Next kc tile
    asm.bind(kc_next);
    asm.load(RAX, 8, false, Place::Frame(S_KC));
    asm.add_imm32(RAX, kc_tile as i32);
    asm.store(Place::Frame(S_KC), RAX, 8);
    asm.jmp(kc_loop);

    // Next jc tile
    asm.bind(jc_next);
    asm.load(RAX, 8, false, Place::Frame(S_JC));
    asm.add_imm32(RAX, GEMM_NC as i32);
    asm.store(Place::Frame(S_JC), RAX, 8);
    asm.jmp(jc_loop);

    // Epilogue
    asm.bind(epilogue);
    asm.vzeroupper();
    for (off, r) in [
        (SAVE_RBX, RBX),
        (SAVE_RBP, RBP),
        (SAVE_R12, R12),
        (SAVE_R13, R13),
        (SAVE_R14, R14),
        (SAVE_R15, R15),
    ] {
        asm.load(r, 8, false, Place::Frame(off));
    }
    asm.release_stack(FRAME_BYTES);
    asm.ret();

    FRAME_BYTES
}
