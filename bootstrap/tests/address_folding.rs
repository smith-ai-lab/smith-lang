//! Indexed and displaced memory address folding in x86-64 and arm64 lowering:
//! `s[i]` folds into a single indexed load with no preceding `lea`/`add`,
//! constant field offsets fold into `[base + disp]`, and edge displacements,
//! special x86-64 registers (`rbp`, `r12`, `r13`), multi-use addresses, and
//! high register pressure execute identically across all targets.

use smith::lower;
use smith::scalar::{self, Binary, Bits, Builder, Compare, Type, Value};
use smith::target::Target;

use crate::Test;
use crate::aarch64;
use crate::machine_code::{self, Machine};
use crate::targets::{runnable, scalar_runs_as, write_all};

pub const MACHINE: &[Test] = &[
    (
        "str_and_slice_byte_indexing_in_loop_folds_without_lea_or_add",
        str_and_slice_byte_indexing_in_loop_folds_without_lea_or_add,
    ),
    (
        "constant_field_offset_loads_and_stores_fold_without_add",
        constant_field_offset_loads_and_stores_fold_without_add,
    ),
    (
        "edge_displacements_scaled_indices_and_special_registers_match_evaluator",
        edge_displacements_scaled_indices_and_special_registers_match_evaluator,
    ),
    (
        "multi_use_addresses_and_spilled_bases_match_evaluator",
        multi_use_addresses_and_spilled_bases_match_evaluator,
    ),
    (
        "arrays_lists_slices_strings_and_structs_match_evaluator_on_all_targets",
        arrays_lists_slices_strings_and_structs_match_evaluator_on_all_targets,
    ),
];

fn compile_source(source: &str) -> scalar::Program {
    lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"))
}

fn check_all_targets(program: &scalar::Program) {
    assert_eq!(scalar::check(program), Ok(()));
    let said = scalar::run(program);
    let targets = runnable();
    for target in Target::ALL {
        let bytes = target.emit(program);
        if aarch64::is_executable(&bytes) {
            let result = aarch64::run(&bytes);
            assert_eq!(
                (result.stdout, result.status),
                (said.stdout.clone(), said.status),
                "aarch64 mismatch on {}",
                target.name()
            );
        }
    }
    for &target in &targets {
        scalar_runs_as(program, target, &said);
    }
}

/// Strips optional 0x66 and REX prefix from an x86-64 instruction, returning
/// `(rex, rest)`.
fn x64_strip_prefix(bytes: &[u8]) -> (u8, &[u8]) {
    let mut at = 0;
    if bytes.get(at) == Some(&0x66) {
        at += 1;
    }
    let mut rex = 0u8;
    if let Some(&b) = bytes.get(at)
        && (0x40..0x50).contains(&b)
    {
        rex = b;
        at += 1;
    }
    (rex, &bytes[at..])
}

/// Whether an x86-64 instruction is `movzx reg, BYTE PTR [base + idx]`
/// (scale 1, non-rsp base, with an index register).
fn is_x64_indexed_byte_load(bytes: &[u8]) -> bool {
    let (rex, rest) = x64_strip_prefix(bytes);
    if rest.len() < 4 || rest[0] != 0x0f || rest[1] != 0xb6 {
        return false;
    }
    let modrm = rest[2];
    let mode = modrm >> 6;
    let rm = modrm & 7;
    if mode == 3 || rm != 4 {
        return false;
    }
    let sib = rest[3];
    let scale = sib >> 6;
    let index_low = (sib >> 3) & 7;
    let base_low = sib & 7;
    let has_index = index_low != 4 || (rex & 2) != 0;
    let base_is_rsp = base_low == 4 && (rex & 1) == 0;
    scale == 0 && has_index && !base_is_rsp
}

/// Whether an x86-64 instruction is a displaced load `mov/movzx reg, [base + disp]`
/// with non-rsp base and non-zero displacement.
fn is_x64_displaced_load(bytes: &[u8]) -> bool {
    let (rex, rest) = x64_strip_prefix(bytes);
    let modrm_at = if rest.first() == Some(&0x8b) {
        1
    } else if rest.len() >= 3 && rest[0] == 0x0f && matches!(rest[1], 0xb6 | 0xb7) {
        2
    } else {
        return false;
    };
    let Some(&modrm) = rest.get(modrm_at) else {
        return false;
    };
    let mode = modrm >> 6;
    let rm = modrm & 7;
    if mode != 1 && mode != 2 {
        return false;
    }
    if rm == 4 {
        let Some(&sib) = rest.get(modrm_at + 1) else {
            return false;
        };
        let base_is_rsp = (sib & 7) == 4 && (rex & 1) == 0;
        if base_is_rsp {
            return false;
        }
    }
    true
}

/// Whether an x86-64 instruction is `lea` or `add`.
fn is_x64_lea_or_add(bytes: &[u8]) -> bool {
    let (_, rest) = x64_strip_prefix(bytes);
    match rest.first() {
        Some(0x8d | 0x01 | 0x03) => true,
        Some(0x81 | 0x83) => rest.get(1).is_some_and(|m| ((m >> 3) & 7) == 0),
        _ => false,
    }
}

/// Whether an arm64 instruction is `ldrb wt, [xn, xm]` (register offset, unshifted).
fn is_arm64_indexed_ldrb(w: u32) -> bool {
    (w & 0xffe0_fc00) == 0x3860_6800
}

/// Whether an arm64 instruction is a displaced load `ldr*/ldur*` with non-sp base
/// and non-zero offset.
fn is_arm64_displaced_load(w: u32) -> bool {
    let rn = (w >> 5) & 0x1f;
    if rn == 31 {
        return false;
    }
    let unsigned_load = (w & 0x3bc0_0000) == 0x3940_0000 && ((w >> 10) & 0xfff) != 0;
    let unscaled_load = (w & 0x3be0_0c00) == 0x3840_0000 && ((w >> 12) & 0x1ff) != 0;
    unsigned_load || unscaled_load
}

/// Whether an arm64 instruction is `add xd, xn, xm` or `add xd, xn, #imm`.
fn is_arm64_add(w: u32) -> bool {
    (w & 0xff20_0000) == 0x8b00_0000 || (w & 0xff80_0000) == 0x9100_0000
}

/// Verifies that indexing a `str` or `Slice[Byte]` inside a loop (`s[i]`)
/// emits a single `movzx reg, BYTE PTR [base + idx]` on x86-64 and
/// `ldrb w, [base, idx]` on arm64 with no preceding `lea` or `add`.
fn str_and_slice_byte_indexing_in_loop_folds_without_lea_or_add() {
    let source = r#"
use std.console (Console, print)
use std.int (wrapping_add)

fn sum_str(s: str) -> u64 {
  mut acc: u64 = 0
  loop i in 0..s.size {
    acc = wrapping_add(acc, s[i])
  }
  acc
}

fn sum_slice(bs: Slice[u8]) -> u64 {
  mut acc: u64 = 0
  loop i in 0..bs.size {
    acc = wrapping_add(acc, bs[i])
  }
  acc
}

fn main() <Console> {
  a = sum_str("hello world 0123456789")
  b = sum_slice([1, 2, 3, 4, 5, 6, 7, 8])
  print("{a} {b}")
}
"#;
    let program = compile_source(source);
    check_all_targets(&program);

    let mut checked_x64 = 0;
    let mut checked_arm64 = 0;
    for target in Target::ALL {
        let bytes = target.emit(&program);
        let Some((machine, insns)) = machine_code::instructions(&bytes) else {
            continue;
        };
        match machine {
            Machine::X86_64 => {
                let mut found = 0;
                for (idx, insn) in insns.iter().enumerate() {
                    let cur = &bytes[insn.at..insn.at + insn.len];
                    if is_x64_indexed_byte_load(cur) {
                        found += 1;
                        if idx > 0 {
                            let prev = &insns[idx - 1];
                            let prev_bytes = &bytes[prev.at..prev.at + prev.len];
                            assert!(
                                !is_x64_lea_or_add(prev_bytes),
                                "x86-64 indexed byte load at {:#x} preceded by lea/add {:02x?}",
                                insn.at,
                                prev_bytes
                            );
                        }
                    }
                }
                assert!(
                    found >= 2,
                    "expected at least 2 folded x86-64 indexed byte loads (str + Slice[u8]), found {found}"
                );
                checked_x64 += 1;
            }
            Machine::Arm64 => {
                let mut found = 0;
                for (idx, insn) in insns.iter().enumerate() {
                    let w = u32::from_le_bytes(bytes[insn.at..insn.at + 4].try_into().unwrap());
                    if is_arm64_indexed_ldrb(w) {
                        found += 1;
                        if idx > 0 {
                            let prev = &insns[idx - 1];
                            let prev_w =
                                u32::from_le_bytes(bytes[prev.at..prev.at + 4].try_into().unwrap());
                            assert!(
                                !is_arm64_add(prev_w),
                                "arm64 indexed ldrb at {:#x} preceded by add {prev_w:#010x}",
                                insn.at
                            );
                        }
                    }
                }
                assert!(
                    found >= 2,
                    "expected at least 2 folded arm64 indexed ldrb loads (str + Slice[u8]), found {found}"
                );
                checked_arm64 += 1;
            }
        }
    }
    assert!(
        checked_x64 >= 1 && checked_arm64 >= 1,
        "expected both x86-64 and arm64 ELF targets to be inspected"
    );
}

/// Verifies that reading a field at a constant byte offset emits `[base + disp]`
/// directly without a separate `add base, disp` or `lea`.
fn constant_field_offset_loads_and_stores_fold_without_add() {
    let u64_t = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let bytes = b.int(Bits::B64, 64);
    let ptr = b.allocate(bytes);

    let off8 = b.int(Bits::B64, 8);
    let p8 = b.binary(Binary::Add, ptr, off8);
    let v1 = b.int(Bits::B64, 0x1122_3344_5566_7788);
    b.store(p8, v1);

    let off24 = b.int(Bits::B64, 24);
    let p24 = b.binary(Binary::Add, ptr, off24);
    let v2 = b.int(Bits::B64, 0x0102_0304_0506_0708);
    b.store(p24, v2);

    let off8_r = b.int(Bits::B64, 8);
    let p8_r = b.binary(Binary::Add, ptr, off8_r);
    let r1 = b.load(u64_t, p8_r);

    let off24_r = b.int(Bits::B64, 24);
    let p24_r = b.binary(Binary::Add, ptr, off24_r);
    let r2 = b.load(u64_t, p24_r);

    let sum = b.binary(Binary::Add, r1, r2);
    write_all(&mut b, &[u64_t], &[sum]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    };
    check_all_targets(&program);

    let mut checked_x64 = 0;
    let mut checked_arm64 = 0;
    for target in Target::ALL {
        let bytes = target.emit(&program);
        let Some((machine, insns)) = machine_code::instructions(&bytes) else {
            continue;
        };
        match machine {
            Machine::X86_64 => {
                let mut disp_loads = 0;
                for (idx, insn) in insns.iter().enumerate() {
                    let cur = &bytes[insn.at..insn.at + insn.len];
                    if is_x64_displaced_load(cur) {
                        disp_loads += 1;
                        if idx > 0 {
                            let prev = &insns[idx - 1];
                            let prev_bytes = &bytes[prev.at..prev.at + prev.len];
                            assert!(
                                !is_x64_lea_or_add(prev_bytes),
                                "x86-64 displaced load at {:#x} preceded by lea/add {:02x?}",
                                insn.at,
                                prev_bytes
                            );
                        }
                    }
                }
                assert!(
                    disp_loads >= 2,
                    "expected at least 2 folded x86-64 displaced loads, found {disp_loads}"
                );
                checked_x64 += 1;
            }
            Machine::Arm64 => {
                let mut disp_loads = 0;
                for (idx, insn) in insns.iter().enumerate() {
                    let w = u32::from_le_bytes(bytes[insn.at..insn.at + 4].try_into().unwrap());
                    if is_arm64_displaced_load(w) {
                        disp_loads += 1;
                        if idx > 0 {
                            let prev = &insns[idx - 1];
                            let prev_w =
                                u32::from_le_bytes(bytes[prev.at..prev.at + 4].try_into().unwrap());
                            assert!(
                                !is_arm64_add(prev_w),
                                "arm64 displaced load at {:#x} preceded by add {prev_w:#010x}",
                                insn.at
                            );
                        }
                    }
                }
                assert!(
                    disp_loads >= 2,
                    "expected at least 2 folded arm64 displaced loads, found {disp_loads}"
                );
                checked_arm64 += 1;
            }
        }
    }
    assert!(
        checked_x64 >= 1 && checked_arm64 >= 1,
        "expected both x86-64 and arm64 ELF targets to be inspected"
    );
}

/// Exercises edge displacements (disp8/disp32 boundary, arm64 scaled imm12
/// boundary 32760 & overflow 32768, unaligned & negative offsets via ldur/stur),
/// scaled indices (scale 1, 2, 4, 8 via Mul and ShiftLeft), combined
/// `[base + idx*scale + disp]`, and preserved registers (`rbp`, `r12`, `r13`
/// on x86-64) across calls.
fn edge_displacements_scaled_indices_and_special_registers_match_evaluator() {
    let u64_t = Type::Int(Bits::B64);
    let u32_t = Type::Int(Bits::B32);
    let u16_t = Type::Int(Bits::B16);
    let u8_t = Type::Int(Bits::B8);

    // Helper function so callers must keep base/index in preserved registers
    // (rbx, rbp, r12, r13, r14, r15 on x86-64).
    let mut helper = Builder::new();
    let p = helper.params(&[u64_t])[0];
    let one = helper.int(Bits::B64, 1);
    let r = helper.binary(Binary::Add, p, one);
    helper.ret(vec![r]);
    let helper_fn = helper.finish(&[u64_t]);

    let mut b = Builder::new();
    // Allocate a buffer large enough for offset 32768 + 8 = 32776 bytes.
    let buf_size = b.int(Bits::B64, 33000);
    let buf0 = b.allocate(buf_size);
    // Keep several bases and indices live across a call so they occupy rbx, rbp, r12, r13, r14, r15.
    let c300 = b.int(Bits::B64, 300);
    let buf_mid = b.binary(Binary::Add, buf0, c300);
    let mut idx_a = b.int(Bits::B64, 3);
    let mut idx_b = b.int(Bits::B64, 5);
    let mut idx_c = b.int(Bits::B64, 7);
    let mut idx_d = b.int(Bits::B64, 2);
    idx_a = b.call(0, vec![idx_a], &[u64_t])[0];
    idx_b = b.call(0, vec![idx_b], &[u64_t])[0];
    idx_c = b.call(0, vec![idx_c], &[u64_t])[0];
    idx_d = b.call(0, vec![idx_d], &[u64_t])[0];

    let mut acc = b.int(Bits::B64, 0);

    // 1. Edge positive displacements: 0, 1, 8, 127, 128, 255, 256, 300, 32760, 32768.
    let disps: &[(u64, Type, u64)] = &[
        (1, u8_t, 0xaa),
        (2, u16_t, 0xbbcc),
        (3, u32_t, 0x1234_5678), // unaligned 4-byte -> arm64 ldur/stur
        (8, u64_t, 0x1111_2222_3333_4444),
        (127, u8_t, 0x7f),
        (128, u8_t, 0x80), // x86-64 disp32 boundary
        (255, u8_t, 0x55),
        (256, u64_t, 0x5555_6666_7777_8888),
        (300, u32_t, 0xdead_beef),
        (301, u64_t, 0x0102_0304_0506_0708), // unaligned > 255 -> arm64 fallback
        (32760, u64_t, 0x9988_7766_5544_3322), // arm64 max scaled u64 imm12 (4095*8)
        (32768, u64_t, 0xfedc_ba98_7654_3210), // arm64 scaled u64 overflow -> fallback
    ];
    for &(off, ty, val) in disps {
        let c = b.int(Bits::B64, off);
        let addr_w = b.binary(Binary::Add, buf0, c);
        let v = match ty {
            Type::Int(bits) => b.int(bits, val),
            _ => unreachable!(),
        };
        b.store(addr_w, v);

        let c2 = b.int(Bits::B64, off);
        let addr_r = b.binary(Binary::Add, buf0, c2);
        let loaded = b.load(ty, addr_r);
        let wide = if ty == u64_t {
            loaded
        } else {
            b.widen(false, loaded, Bits::B64)
        };
        acc = b.binary(Binary::Add, acc, wide);
    }

    // 2. Negative displacements relative to `buf_mid` (`buf0 + 300`): -8, -128, -129, -256, -257.
    for &(neg, val) in &[
        (-8i64, 0x1001u64),
        (-128i64, 0x2002u64),
        (-129i64, 0x3003u64),
        (-256i64, 0x4004u64),
        (-257i64, 0x5005u64),
    ] {
        let c = b.int(Bits::B64, neg as u64);
        let addr_w = b.binary(Binary::Add, buf_mid, c);
        let v = b.int(Bits::B64, val);
        b.store(addr_w, v);

        let c2 = b.int(Bits::B64, neg as u64);
        let addr_r = b.binary(Binary::Add, buf_mid, c2);
        let loaded = b.load(u64_t, addr_r);
        acc = b.binary(Binary::Add, acc, loaded);
    }

    // 3. Indexed loads and stores with scale 1, 2, 4, 8 (via Mul and ShiftLeft)
    //    and combined `[base + idx*scale + disp]`.
    for &(idx, scale, use_shift, disp, ty, val) in &[
        (idx_a, 1u64, false, 0u64, u8_t, 0x42u64),
        (idx_b, 2u64, false, 0u64, u16_t, 0x4321u64),
        (idx_c, 4u64, true, 0u64, u32_t, 0x1357_2468u64),
        (idx_d, 8u64, true, 0u64, u64_t, 0x0a0b_0c0d_0e0f_1011u64),
        (idx_a, 8u64, false, 16u64, u64_t, 0x2222_3333_4444_5555u64),
        (idx_b, 4u64, false, 140u64, u32_t, 0xabcd_ef01u64),
        (idx_c, 1u64, false, 32u64, u8_t, 0x99u64),
    ] {
        let make_addr = |b: &mut Builder| -> Value {
            let scaled = if scale == 1 {
                idx
            } else if use_shift {
                let s = b.int(Bits::B64, u64::from(scale.trailing_zeros()));
                b.binary(Binary::ShiftLeft, idx, s)
            } else {
                let s = b.int(Bits::B64, scale);
                b.binary(Binary::Mul, idx, s)
            };
            let base_idx = b.binary(Binary::Add, buf_mid, scaled);
            if disp == 0 {
                base_idx
            } else {
                let d = b.int(Bits::B64, disp);
                b.binary(Binary::Add, base_idx, d)
            }
        };
        let aw = make_addr(&mut b);
        let v = match ty {
            Type::Int(bits) => b.int(bits, val),
            _ => unreachable!(),
        };
        b.store(aw, v);

        let ar = make_addr(&mut b);
        let loaded = b.load(ty, ar);
        let wide = if ty == u64_t {
            loaded
        } else {
            b.widen(false, loaded, Bits::B64)
        };
        acc = b.binary(Binary::Add, acc, wide);
    }

    // Use all preserved values at the end so they stay live across the whole function.
    acc = b.binary(Binary::Add, acc, idx_a);
    acc = b.binary(Binary::Add, acc, idx_b);
    acc = b.binary(Binary::Add, acc, idx_c);
    acc = b.binary(Binary::Add, acc, idx_d);

    write_all(&mut b, &[u64_t], &[acc]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![helper_fn, b.finish(&[])],
        main: 1,
    };
    check_all_targets(&program);
}

/// Verifies multi-use address expressions (`addr = base + offset` used by
/// multiple loads/stores or returned) and high register pressure (spilled base
/// and index) produce identical results on all targets.
fn multi_use_addresses_and_spilled_bases_match_evaluator() {
    let u64_t = Type::Int(Bits::B64);
    let mut b = Builder::new();

    let sz = b.int(Bits::B64, 256);
    let base = b.allocate(sz);
    let idx = b.int(Bits::B64, 4);

    // Create 28 live locals to force spilling of base/index on both x86-64 and arm64.
    let mut live = Vec::new();
    let mut seed = b.int(Bits::B64, 13);
    let step = b.int(Bits::B64, 29);
    for _ in 0..28 {
        seed = b.binary(Binary::Add, seed, step);
        live.push(seed);
    }

    // Multi-use displaced address: store, then load from the SAME address value.
    let off16 = b.int(Bits::B64, 16);
    let shared_addr = b.binary(Binary::Add, base, off16);
    let val_a = b.int(Bits::B64, 0x1234_5678_9abc_def0);
    b.store(shared_addr, val_a);
    let read_a = b.load(u64_t, shared_addr);

    // Multi-use scaled offset: shared between two different base+offset accesses.
    let eight = b.int(Bits::B64, 8);
    let shared_scaled = b.binary(Binary::Mul, idx, eight);
    let addr1 = b.binary(Binary::Add, base, shared_scaled);
    let val_b = b.int(Bits::B64, 0x0fed_cba9_8765_4321);
    b.store(addr1, val_b);
    let addr2 = b.binary(Binary::Add, base, shared_scaled);
    let read_b = b.load(u64_t, addr2);

    // Single-use folded indexed load/store under spill pressure.
    let eight2 = b.int(Bits::B64, 8);
    let off_s = b.binary(Binary::Mul, idx, eight2);
    let addr_w = b.binary(Binary::Add, base, off_s);
    let val_c = b.binary(Binary::Add, read_a, read_b);
    b.store(addr_w, val_c);

    let eight3 = b.int(Bits::B64, 8);
    let off_r = b.binary(Binary::Mul, idx, eight3);
    let addr_r = b.binary(Binary::Add, base, off_r);
    let mut total = b.load(u64_t, addr_r);

    // Loop that reads all 28 live locals so they stay live across the memory ops.
    let (head, params) = b.block(&[u64_t, u64_t]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);
    let zero = b.int(Bits::B64, 0);
    let limit = b.int(Bits::B64, 4);
    b.jump(head, vec![zero, total]);

    b.at(head);
    let more = b.compare(Compare::LessU, params[0], limit);
    b.switch(more, vec![(done, vec![]), (body, vec![])]);

    b.at(body);
    let one = b.int(Bits::B64, 1);
    let next_i = b.binary(Binary::Add, params[0], one);
    let next_acc = b.binary(Binary::Add, params[1], params[0]);
    b.jump(head, vec![next_i, next_acc]);

    b.at(done);
    total = params[1];
    for v in live {
        total = b.binary(Binary::Add, total, v);
    }
    write_all(&mut b, &[u64_t], &[total]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    };
    check_all_targets(&program);
}

/// Runs a Smith program exercising arrays, lists, slices, strings, and structs
/// (both reads and writes, including nested struct fields and loops) across all
/// targets.
fn arrays_lists_slices_strings_and_structs_match_evaluator_on_all_targets() {
    let source = r#"
use std.console (Console, print)
use std.int (wrapping_add)

struct Entry {
  tag: u8
  count: u32
  value: u64
}

fn sum_entries(xs: List[Entry]) -> u64 {
  mut acc: u64 = 0
  loop i in 0..xs.size {
    acc = wrapping_add(acc, xs[i].tag)
    acc = wrapping_add(acc, xs[i].count)
    acc = wrapping_add(acc, xs[i].value)
  }
  acc
}

fn main() <Console, Alloc> {
  // Fixed-size array read/write in a loop.
  mut arr: [6]u64 = [10, 20, 30, 40, 50, 60]
  loop i in 0..6 {
    arr[i] = wrapping_add(arr[i], i * 3)
  }
  mut arr_sum: u64 = 0
  loop i in 0..6 {
    arr_sum = wrapping_add(arr_sum, arr[i])
  }

  // List of structs read/write.
  mut xs: List[Entry] = [
    Entry(tag: 1, count: 10, value: 100),
    Entry(tag: 2, count: 20, value: 200),
    Entry(tag: 3, count: 30, value: 300),
    Entry(tag: 4, count: 40, value: 400),
  ]
  xs[2] = Entry(tag: 9, count: 90, value: 900)
  entry_sum = sum_entries(xs)

  // String and Slice[u8] indexing.
  text = "smith-address-folding"
  mut str_sum: u64 = 0
  loop i in 0..text.size {
    str_sum = wrapping_add(str_sum, text[i])
  }
  bs: Slice[u8] = [11, 22, 33, 44, 55, 66]
  mut slice_sum: u64 = 0
  loop i in 0..bs.size {
    slice_sum = wrapping_add(slice_sum, bs[i])
  }

  print("{arr_sum} {entry_sum} {str_sum} {slice_sum}")
}
"#;
    let program = compile_source(source);
    check_all_targets(&program);
}
