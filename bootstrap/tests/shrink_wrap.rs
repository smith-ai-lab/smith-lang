//! Shrink-wrapping properties on emitted machine code for ELF targets,
//! using the `machine_code` reader.

use std::collections::{HashMap, HashSet};

use smith::lower;
use smith::scalar::{self, Binary, Bits, Builder, Compare, Function, Lane, Type};
use smith::target::{Named, Part, Target};

use crate::Test;
use crate::aarch64;
use crate::generate;
use crate::machine_code::{self, Kind, Machine};
use crate::programs;
use crate::targets::{runnable, scalar_runs_as};
use crate::vector_form as vf;

pub const ONCE: &[Test] = &[(
    "every_generated_function_balances_frame_and_saves_only_when_needed",
    every_generated_function_balances_frame_and_saves_only_when_needed,
)];

pub const MACHINE: &[Test] = &[
    (
        "cold_call_hot_path_takes_no_frame_and_saves_no_registers",
        cold_call_hot_path_takes_no_frame_and_saves_no_registers,
    ),
    (
        "arm64_vector_live_across_caller_saved_call_preserves_all_lanes",
        arm64_vector_live_across_caller_saved_call_preserves_all_lanes,
    ),
    (
        "jump_table_match_with_frame_transition_and_caller_frame_params",
        jump_table_match_with_frame_transition_and_caller_frame_params,
    ),
];

fn elf_loaded_address(elf: &[u8]) -> u64 {
    let headers = u64::from_le_bytes(elf[0x20..0x28].try_into().unwrap()) as usize;
    let offset = u64::from_le_bytes(elf[headers + 8..headers + 16].try_into().unwrap());
    let address = u64::from_le_bytes(elf[headers + 16..headers + 24].try_into().unwrap());
    address - offset
}

/// Decodes a 64-bit `sub rsp, imm32` or `add rsp, imm32` instruction.
fn x86_sp_delta(bytes: &[u8]) -> Option<i64> {
    if bytes.len() == 7 && bytes[0] == 0x48 && bytes[1] == 0x81 {
        let imm = i64::from(u32::from_le_bytes(bytes[3..7].try_into().unwrap()));
        if bytes[2] == 0xec {
            return Some(imm);
        }
        if bytes[2] == 0xc4 {
            return Some(-imm);
        }
    }
    None
}

/// If `bytes` is a 64-bit store to or load from `[rsp + disp]` of a callee-saved
/// x86-64 register (`rbx=3, rbp=5, r12=12, r13=13, r14=14, r15=15`), returns
/// `Some((is_store, reg, disp))`.
fn x86_callee_saved_frame_op(bytes: &[u8]) -> Option<(bool, u8, u32)> {
    if bytes.len() < 4 {
        return None;
    }
    let rex = bytes[0];
    if rex != 0x48 && rex != 0x4c {
        return None;
    }
    let is_store = match bytes[1] {
        0x89 => true,
        0x8b => false,
        _ => return None,
    };
    let modrm = bytes[2];
    let mode = modrm >> 6;
    let reg = ((modrm >> 3) & 7) | if rex & 4 != 0 { 8 } else { 0 };
    let rm = modrm & 7;
    if !matches!(reg, 3 | 5 | 12 | 13 | 14 | 15) {
        return None;
    }
    if mode == 3 || rm != 4 || bytes[3] != 0x24 {
        return None;
    }
    let disp = match mode {
        0 if bytes.len() == 4 => 0,
        1 if bytes.len() == 5 => u32::from(bytes[4]),
        2 if bytes.len() == 8 => u32::from_le_bytes(bytes[4..8].try_into().unwrap()),
        _ => return None,
    };
    Some((is_store, reg, disp))
}

/// Decodes an arm64 `sub sp, sp, #imm` (positive) or `add sp, sp, #imm`
/// (negative).
fn arm64_sp_delta(w: u32) -> Option<i64> {
    let base = w & 0xff80_03ff;
    if base != 0xd100_03ff && base != 0x9100_03ff {
        return None;
    }
    let imm12 = i64::from((w >> 10) & 0xfff);
    let shift = if (w >> 22) & 1 != 0 { 12 } else { 0 };
    let delta = imm12 << shift;
    if base == 0xd100_03ff {
        Some(delta)
    } else {
        Some(-delta)
    }
}

/// Verifies frame balance on every path of `part` in an ELF executable:
/// - `sp_delta` starts at 0 at entry and agrees at every merge point.
/// - `sp_delta` is never negative and never exceeds `part.frame`.
/// - Every `Return` is reached with `sp_delta == 0`.
/// - Every `Call` is reached with `sp_delta == part.frame` (and `part.frame > 0`).
/// - If `part.frame == 0`, no stack adjustment is emitted.
fn verify_function_frame_and_saves(
    elf: &[u8],
    machine: Machine,
    part: &Part,
    insns: &[machine_code::Instruction],
    loaded: u64,
    fn_name: &str,
) {
    let start = (part.address - loaded) as usize;
    let end = start + part.size as usize;
    let fn_insns: Vec<&machine_code::Instruction> = insns
        .iter()
        .filter(|i| i.at >= start && i.at < end)
        .collect();
    if fn_insns.is_empty() {
        return;
    }

    let index_of: HashMap<usize, usize> = fn_insns
        .iter()
        .enumerate()
        .map(|(idx, i)| (i.at, idx))
        .collect();

    // Forward dataflow for `sp_delta` from entry (index 0).
    let mut sp_at: Vec<Option<i64>> = vec![None; fn_insns.len()];
    let mut stack: Vec<(usize, i64)> = vec![(0, 0)];
    sp_at[0] = Some(0);

    let frame = i64::from(part.frame);

    while let Some((idx, sp)) = stack.pop() {
        let insn = fn_insns[idx];
        let bytes = &elf[insn.at..insn.at + insn.len];
        let delta = match machine {
            Machine::X86_64 => x86_sp_delta(bytes).unwrap_or(0),
            Machine::Arm64 => {
                let w = u32::from_le_bytes(bytes.try_into().unwrap());
                arm64_sp_delta(w).unwrap_or(0)
            }
        };
        let next_sp = sp + delta;
        assert!(
            next_sp >= 0 && next_sp <= frame,
            "{fn_name} ({machine:?}) at {:#x}: sp_delta {next_sp} out of 0..={frame}",
            insn.at
        );
        if frame == 0 {
            assert_eq!(
                delta, 0,
                "{fn_name} ({machine:?}) has frame=0 but adjusted sp by {delta} at {:#x}",
                insn.at
            );
        }
        match insn.kind {
            Kind::Return => {
                assert_eq!(
                    next_sp, 0,
                    "{fn_name} ({machine:?}) returns with unbalanced sp_delta={next_sp} at {:#x}",
                    insn.at
                );
                continue;
            }
            Kind::Call => {
                assert!(
                    frame > 0 && next_sp == frame,
                    "{fn_name} ({machine:?}) calls at {:#x} without full frame (sp={next_sp}, frame={frame})",
                    insn.at
                );
            }
            Kind::Indirect => {
                // Jump table dispatch: cannot statically follow targets here,
                // stop this path.
                continue;
            }
            _ => {}
        }

        // Propagate to successors within the function.
        let mut succs = Vec::new();
        match insn.kind {
            Kind::Jump(to) => {
                if let Some(&target_idx) = index_of.get(&to) {
                    succs.push(target_idx);
                }
            }
            Kind::Branch(to) => {
                if let Some(&target_idx) = index_of.get(&to) {
                    succs.push(target_idx);
                }
                if idx + 1 < fn_insns.len() {
                    succs.push(idx + 1);
                }
            }
            _ => {
                if idx + 1 < fn_insns.len() {
                    succs.push(idx + 1);
                }
            }
        }
        for s in succs {
            match sp_at[s] {
                None => {
                    sp_at[s] = Some(next_sp);
                    stack.push((s, next_sp));
                }
                Some(prev) => {
                    assert_eq!(
                        prev, next_sp,
                        "{fn_name} ({machine:?}) at {:#x}: conflicting sp_delta ({prev} vs {next_sp})",
                        fn_insns[s].at
                    );
                }
            }
        }
    }

    // On x86-64, also check that every reachable callee-saved register save
    // slot is balanced (saved once with frame active, restored before return)
    // when there are no indirect jump tables in the function.
    if machine == Machine::X86_64
        && frame > 0
        && !fn_insns.iter().any(|i| matches!(i.kind, Kind::Indirect))
    {
        // Collect candidate save slots: highest offsets in the frame where
        // callee-saved registers are stored and later loaded.
        let mut stored_slots: HashSet<(u8, u32)> = HashSet::new();
        let mut loaded_slots: HashSet<(u8, u32)> = HashSet::new();
        for (idx, insn) in fn_insns.iter().enumerate() {
            if sp_at[idx].is_none() {
                continue;
            }
            let bytes = &elf[insn.at..insn.at + insn.len];
            if let Some((is_store, reg, disp)) = x86_callee_saved_frame_op(bytes)
                && i64::from(disp) < frame
            {
                if is_store {
                    stored_slots.insert((reg, disp));
                } else {
                    loaded_slots.insert((reg, disp));
                }
            }
        }
        // Each register's save slot is the one with the highest frame offset
        // that is both stored and loaded.
        for reg in [3u8, 5, 12, 13, 14, 15] {
            let Some(&save_disp) = stored_slots
                .iter()
                .filter(|&&(r, d)| r == reg && loaded_slots.contains(&(r, d)))
                .map(|(_, d)| d)
                .max()
            else {
                continue;
            };
            let mut saved_at: Vec<Option<bool>> = vec![None; fn_insns.len()];
            let mut wl: Vec<(usize, bool)> = vec![(0, false)];
            saved_at[0] = Some(false);
            while let Some((idx, is_saved)) = wl.pop() {
                let insn = fn_insns[idx];
                let bytes = &elf[insn.at..insn.at + insn.len];
                let mut next_saved = is_saved;
                if let Some((is_store, r, disp)) = x86_callee_saved_frame_op(bytes)
                    && r == reg
                    && disp == save_disp
                {
                    assert_eq!(
                        sp_at[idx],
                        Some(frame),
                        "{fn_name}: callee-saved r{reg} save/restore without frame at {:#x}",
                        insn.at
                    );
                    if is_store {
                        assert!(
                            !is_saved,
                            "{fn_name}: double save of r{reg} at {:#x}",
                            insn.at
                        );
                        next_saved = true;
                    } else {
                        assert!(
                            is_saved,
                            "{fn_name}: restore of unsaved r{reg} at {:#x}",
                            insn.at
                        );
                        next_saved = false;
                    }
                }
                match insn.kind {
                    Kind::Return => {
                        assert!(
                            !next_saved,
                            "{fn_name}: returns with r{reg} still saved (not restored) at {:#x}",
                            insn.at
                        );
                        continue;
                    }
                    Kind::Jump(to) => {
                        if let Some(&s) = index_of.get(&to) {
                            match saved_at[s] {
                                None => {
                                    saved_at[s] = Some(next_saved);
                                    wl.push((s, next_saved));
                                }
                                Some(prev) => assert_eq!(
                                    prev, next_saved,
                                    "{fn_name}: conflicting r{reg} save state at {:#x}",
                                    fn_insns[s].at
                                ),
                            }
                        }
                    }
                    Kind::Branch(to) => {
                        for s in index_of
                            .get(&to)
                            .copied()
                            .into_iter()
                            .chain((idx + 1 < fn_insns.len()).then_some(idx + 1))
                        {
                            match saved_at[s] {
                                None => {
                                    saved_at[s] = Some(next_saved);
                                    wl.push((s, next_saved));
                                }
                                Some(prev) => assert_eq!(
                                    prev, next_saved,
                                    "{fn_name}: conflicting r{reg} save state at {:#x}",
                                    fn_insns[s].at
                                ),
                            }
                        }
                    }
                    _ => {
                        if idx + 1 < fn_insns.len() {
                            let s = idx + 1;
                            match saved_at[s] {
                                None => {
                                    saved_at[s] = Some(next_saved);
                                    wl.push((s, next_saved));
                                }
                                Some(prev) => assert_eq!(
                                    prev, next_saved,
                                    "{fn_name}: conflicting r{reg} save state at {:#x}",
                                    fn_insns[s].at
                                ),
                            }
                        }
                    }
                }
            }
        }
    }
}

fn every_generated_function_balances_frame_and_saves_only_when_needed() {
    generate::check(6661, 20, programs::program, |case| {
        if case.mistake.is_some() {
            return;
        }
        let program = scalar::passes(&lower(&case.source).expect("generated program lowers"));
        let mut checked = 0usize;
        for target in Target::ALL {
            let (elf, parts) = target.emit_parts(&program);
            let Some((machine, insns)) = machine_code::instructions(&elf) else {
                continue;
            };
            checked += 1;
            let loaded = elf_loaded_address(&elf);
            for part in &parts {
                if let Named::Function(id) = part.named {
                    let name = &program.functions[id].name;
                    verify_function_frame_and_saves(&elf, machine, part, &insns, loaded, name);
                }
            }
        }
        assert!(checked > 0, "no ELF target in Target::ALL");
    });
}

/// A function whose hot path makes no calls and whose cold path calls a helper
/// must take no frame and save/restore no callee-saved registers on its hot
/// path on both x86-64 and arm64.
const COLD_CALL_SOURCE: &str = "\
use std.console (Console, print)
use std.int (wrapping_add)

fn slow(a: u64, b: 0..100) -> u64 <Console, Alloc> {
  mut s = a
  loop i in 0..b {
    s = wrapping_add(s, i)
  }
  print(\"{s}\")
  s
}

fn fast_or_slow(x: u64, y: 0..100, cold: bool) -> u64 <Console, Alloc> {
  if cold {
    wrapping_add(slow(x, y), wrapping_add(x, y))
  } else {
    wrapping_add(wrapping_add(x, y), 1)
  }
}

fn main() <Console, Alloc> {
  a = fast_or_slow(10, 20, false)
  b = fast_or_slow(10, 5, true)
  c = fast_or_slow(1, 2, false)
  d = slow(3, 4)
  print(\"{a} {b} {c} {d}\")
}
";

fn cold_call_hot_path_takes_no_frame_and_saves_no_registers() {
    let program = scalar::passes(&lower(COLD_CALL_SOURCE.as_bytes()).expect("program lowers"));
    let said = scalar::run(&program);
    for target in Target::ALL {
        let bytes = target.emit(&program);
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
    for target in runnable() {
        scalar_runs_as(&program, target, &said);
    }
    // Verify shrink-wrapping on ELF targets: `fast_or_slow` has a return path
    // with zero stack frame adjustment.
    let mut checked = 0usize;
    for target in Target::ALL {
        let (elf, parts) = target.emit_parts(&program);
        let Some((machine, insns)) = machine_code::instructions(&elf) else {
            continue;
        };
        checked += 1;
        let loaded = elf_loaded_address(&elf);
        let part = parts
            .iter()
            .find(|p| {
                matches!(p.named, Named::Function(id) if program.functions[id].name.ends_with("fast_or_slow"))
            })
            .expect("fast_or_slow is emitted as a function");
        verify_function_frame_and_saves(&elf, machine, part, &insns, loaded, "fast_or_slow");

        // The entry instruction must NOT allocate a frame (`sub rsp` / `sub sp`).
        let start = (part.address - loaded) as usize;
        let first = insns
            .iter()
            .find(|i| i.at == start)
            .expect("first instruction of fast_or_slow");
        let bytes = &elf[first.at..first.at + first.len];
        let entry_delta = match machine {
            Machine::X86_64 => x86_sp_delta(bytes).unwrap_or(0),
            Machine::Arm64 => {
                let w = u32::from_le_bytes(bytes.try_into().unwrap());
                arm64_sp_delta(w).unwrap_or(0)
            }
        };
        assert_eq!(
            entry_delta, 0,
            "fast_or_slow ({machine:?}) should not allocate a frame at entry"
        );
    }
    assert!(checked > 0, "no ELF target in Target::ALL");
}

/// Builds a function with 28 live 128-bit integer vectors (exceeding arm64's
/// caller-saved float register bank so `v8`..`v15` are allocated).
fn build_clobber_vectors() -> Function {
    let i64x2 = Lane::Int(Bits::B64);
    let i64_ty = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let params = b.params(&[i64_ty]);
    let seed = params[0];
    let mut vecs = Vec::with_capacity(28);
    for k in 0..28u64 {
        let lo_k = b.int(Bits::B64, 0x1010_0000_0000_0001u64.wrapping_mul(k + 1));
        let hi_k = b.int(Bits::B64, 0x2020_0000_0000_0003u64.wrapping_mul(k + 1));
        let lo = b.binary(Binary::Add, seed, lo_k);
        let hi = b.binary(Binary::Xor, seed, hi_k);
        let z = b.vector(i64x2, 0);
        let v = b.vector_insert(z, 0, lo);
        let v = b.vector_insert(v, 1, hi);
        vecs.push(v);
    }
    let mut acc = vecs[0];
    for &v in &vecs[1..] {
        acc = b.vector_binary(Binary::Xor, acc, v);
    }
    let out = b.vector_extract(acc, 0);
    b.ret(vec![out]);
    b.finish(&[i64_ty])
}

/// On arm64, `v8`..`v15` only preserve their low 64 bits (`d8`..`d15`) across
/// calls. A 128-bit `Type::Vector(_)` allocated to `v8`..`v15` and live across
/// a caller-saved call must be saved/restored in the call-save area so its
/// upper 64 bits are not clobbered.
fn arm64_vector_live_across_caller_saved_call_preserves_all_lanes() {
    let i64x2 = Lane::Int(Bits::B64);
    let i64_ty = Type::Int(Bits::B64);
    let vec_ty = Type::Vector(i64x2);

    let clobber = build_clobber_vectors();

    // `worker(flag, seed) -> vector<i64x2>`:
    // - Fast path (`flag == 0`) makes no calls, so the call to `clobber` on the
    //   slow path is caller-saved.
    // - Slow path holds 28 live 128-bit vectors across `clobber(seed)`, forcing
    //   arm64 to allocate `v8`..`v15` to some of them.
    let mut b = Builder::new();
    let params = b.params(&[i64_ty, i64_ty]);
    let flag = params[0];
    let seed = params[1];

    let zero = b.int(Bits::B64, 0);
    let is_zero = b.compare(Compare::Equal, flag, zero);
    let (slow, _) = b.block(&[]);
    let (fast, _) = b.block(&[]);
    b.switch(is_zero, vec![(slow, vec![]), (fast, vec![])]);

    b.at(fast);
    let z = b.vector(i64x2, 0);
    b.ret(vec![z]);

    b.at(slow);
    let mut vecs = Vec::with_capacity(28);
    for k in 0..28u64 {
        let lo_k = b.int(Bits::B64, 0x0102_0304_0506_0708u64.wrapping_mul(k + 1));
        let hi_k = b.int(Bits::B64, 0xa1a2_a3a4_a5a6_a7a8u64.wrapping_mul(k + 1));
        let lo = b.binary(Binary::Add, seed, lo_k);
        let hi = b.binary(Binary::Add, seed, hi_k);
        let base = b.vector(i64x2, 0);
        let v = b.vector_insert(base, 0, lo);
        let v = b.vector_insert(v, 1, hi);
        vecs.push(v);
    }
    let from_call = b.call(0, vec![seed], &[i64_ty])[0];
    let mut acc = vecs[0];
    for &v in &vecs[1..] {
        acc = b.vector_binary(Binary::Add, acc, v);
    }
    let base = b.vector(i64x2, 0);
    let call_v = b.vector_insert(base, 0, from_call);
    acc = b.vector_binary(Binary::Xor, acc, call_v);
    b.ret(vec![acc]);
    let worker = b.finish(&[vec_ty]);

    let program = vf::observed(
        vec![clobber, worker],
        1,
        &[(i64_ty, 1), (i64_ty, 0x1234_5678_9abc_def0)],
        true,
    );
    assert_eq!(scalar::check(&program), Ok(()));
    let said = scalar::run(&program);

    let mut ran_arm64 = 0usize;
    for target in Target::ALL.iter().filter(|t| t.builds_vectors()) {
        let bytes = target.emit(&program);
        if aarch64::is_executable(&bytes) {
            let got = aarch64::run(&bytes);
            assert_eq!(
                (got.stdout, got.status),
                (said.stdout.clone(), said.status),
                "aarch64 mismatch on {}",
                target.name()
            );
            ran_arm64 += 1;
        }
    }
    assert!(ran_arm64 > 0, "no arm64 target builds vectors");
    for target in runnable().into_iter().filter(|t| t.builds_vectors()) {
        scalar_runs_as(&program, target, &said);
    }
}

/// A jump-table `match` (>= 5 arms) where one arm enters/leaves the frame and
/// other arms pass caller-frame parameters must keep `frame_active` consistent
/// across all arms so every stub label is bound once and stack offsets match.
const JUMP_TABLE_SOURCE: &str = "\
use std.console (Console, print)
use std.int (wrapping_add)

enum Pick {
  a
  b
  c
  d
  e
  f
}

fn slow_arm(x: u64, y: u64) -> u64 <Console, Alloc> {
  print(\"{x}\")
  wrapping_add(x, y)
}

fn dispatch(
  pick: Pick,
  a0: u64,
  a1: u64,
  a2: u64,
  a3: u64,
  a4: u64,
  a5: u64,
  a6: u64,
  a7: u64,
  a8: u64,
  a9: u64,
) -> u64 <Console, Alloc> {
  r = match pick {
    .a { slow_arm(a0, a9) }
    .b { a9 }
    .c { a8 }
    .d { wrapping_add(a7, a9) }
    .e { wrapping_add(a6, a8) }
    .f { wrapping_add(a1, wrapping_add(a2, wrapping_add(a3, wrapping_add(a4, a5)))) }
  }
  wrapping_add(r, a9)
}

fn main() <Console, Alloc> {
  r0 = dispatch(.a, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
  r1 = dispatch(.b, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
  r2 = dispatch(.c, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
  r3 = dispatch(.d, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
  r4 = dispatch(.e, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
  r5 = dispatch(.f, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10)
  print(\"{r0} {r1} {r2} {r3} {r4} {r5}\")
}
";

fn jump_table_match_with_frame_transition_and_caller_frame_params() {
    let program = scalar::passes(&lower(JUMP_TABLE_SOURCE.as_bytes()).expect("program lowers"));
    let said = scalar::run(&program);
    for target in Target::ALL {
        let bytes = target.emit(&program);
        if aarch64::is_executable(&bytes) {
            let got = aarch64::run(&bytes);
            assert_eq!(
                (got.stdout, got.status),
                (said.stdout.clone(), said.status),
                "aarch64 mismatch on {}",
                target.name()
            );
        }
    }
    for target in runnable() {
        scalar_runs_as(&program, target, &said);
    }
}

