//! Short `rel8` branch relaxation on x86-64: nearby `jmp` and `jcc`
//! instructions whose targets lie within `-128..=127` bytes shrink to 2-byte
//! `0xEB` / `0x70..=0x7F` encodings while keeping all labels, jump tables,
//! `rip`-relative data/call fixups, and `--map` `at` entries exact.

use std::collections::HashSet;

use smith::lower;
use smith::scalar::{self, Binary, Bits, Builder, Compare, Type};
use smith::target::{Part, Target};

use crate::Test;
use crate::aarch64;
use crate::generate;
use crate::machine_code::{self, Kind, Machine};
use crate::programs;
use crate::targets::{runnable, scalar_runs_as, write_all};

pub const ONCE: &[Test] = &[
    (
        "map_at_entries_remain_exact_instruction_boundaries_after_branch_relaxation",
        map_at_entries_remain_exact_instruction_boundaries_after_branch_relaxation,
    ),
    (
        "generated_programs_resolve_all_x86_64_branches_to_instruction_boundaries",
        generated_programs_resolve_all_x86_64_branches_to_instruction_boundaries,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "tight_byte_scan_loop_uses_short_rel8_jumps_on_x86_64",
        tight_byte_scan_loop_uses_short_rel8_jumps_on_x86_64,
    ),
    (
        "mixed_short_and_long_branches_around_128_byte_boundary_resolve_and_run",
        mixed_short_and_long_branches_around_128_byte_boundary_resolve_and_run,
    ),
    (
        "jump_tables_data_loads_and_calls_mixed_with_short_jumps_match_evaluator",
        jump_tables_data_loads_and_calls_mixed_with_short_jumps_match_evaluator,
    ),
];

const BYTE_SCAN_SOURCE: &str = r#"
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn scan_bytes(xs: List[u8]) -> u64 {
  mut acc: u64 = 0
  loop i in 0..xs.size {
    b = xs[i]
    if b == 32 {
      acc = wrapping_add(acc, 1)
    } else if b >= 48 and b <= 57 {
      acc = wrapping_add(acc, 10)
    }
  }
  acc
}

fn main() <Console, Alloc> {
  mut xs: List[u8] = []
  loop i in 0..64 {
    push(mut xs, (i * 7 + 25) % 96)
  }
  a = scan_bytes(xs)
  print("{a}")
}
"#;

const MIXED_TABLES_DATA_CALLS_SOURCE: &str = r#"
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.list (push)

fn dispatch(k: u64, x: u64) -> u64 {
  match k {
    0 { wrapping_add(x, 11) }
    1 { wrapping_mul(x, 3) }
    2 { wrapping_add(wrapping_mul(x, 5), 2) }
    3 { wrapping_add(x, 29) }
    4 { wrapping_mul(x, 7) }
    5 { wrapping_add(wrapping_mul(x, 2), 9) }
    6 { wrapping_add(x, 41) }
    7 { wrapping_mul(x, 11) }
    8 { wrapping_add(wrapping_mul(x, 3), 4) }
    9 { wrapping_add(x, 53) }
    10 { wrapping_mul(x, 13) }
    11 { wrapping_add(wrapping_mul(x, 6), 1) }
    _ { x }
  }
}

fn score(xs: List[u8], s: str) -> u64 {
  mut total: u64 = 0
  loop i in 0..xs.size {
    total = wrapping_add(total, dispatch(xs[i] % 13, total))
    if i < s.size {
      if s[i] == 45 {
        total = wrapping_add(total, 7)
      } else {
        total = wrapping_add(total, s[i])
      }
    }
  }
  total
}

fn main() <Console, Alloc> {
  mut xs: List[u8] = []
  loop i in 0..16 { push(mut xs, i) }
  a = score(xs, "smith-lang-x86-64")
  b = score(xs, "another-text-here")
  print("{a} {b}")
}
"#;

fn compile_source(source: &str) -> scalar::Program {
    scalar::passes(&lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}")))
}

fn check_all_targets(program: &scalar::Program) {
    assert_eq!(scalar::check(program), Ok(()));
    let said = scalar::run(program);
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
    for target in runnable() {
        scalar_runs_as(program, target, &said);
    }
}

/// The virtual load address of an ELF executable's first segment.
fn elf_loaded_address(executable: &[u8]) -> u64 {
    let headers = u64::from_le_bytes(executable[0x20..0x28].try_into().unwrap()) as usize;
    u64::from_le_bytes(executable[headers + 16..headers + 24].try_into().unwrap())
}

/// The file offset where the executable's code ends, before static data.
fn code_end_offset(executable: &[u8], parts: &[Part]) -> usize {
    let loaded = elf_loaded_address(executable);
    parts
        .last()
        .map_or(0, |p| (p.address + p.size - loaded) as usize)
}

/// Runs `check` on every ELF x86-64 target in `Target::ALL`.
fn for_x86_64_elf(
    program: &scalar::Program,
    mut check: impl FnMut(&[u8], &[Part], &[machine_code::Instruction]),
) {
    let mut checked = 0usize;
    for target in Target::ALL {
        let (executable, parts) = target.emit_parts(program);
        let Some((Machine::X86_64, found)) = machine_code::instructions(&executable) else {
            continue;
        };
        checked += 1;
        check(&executable, &parts, &found);
    }
    assert!(checked > 0, "no target in Target::ALL is an x86-64 ELF");
}

/// Verifies every decoded x86-64 jump and conditional branch within the code
/// region (`0..code_end`) targets an exact decoded instruction boundary.
fn assert_all_branch_targets_valid(found: &[machine_code::Instruction], code_end: usize) {
    let code_insns: Vec<&machine_code::Instruction> =
        found.iter().filter(|i| i.at < code_end).collect();
    let starts: HashSet<usize> = code_insns.iter().map(|i| i.at).collect();
    for insn in code_insns {
        match insn.kind {
            Kind::Jump(to) | Kind::Branch(to) => {
                assert!(
                    starts.contains(&to),
                    "branch at {:#x} (len {}) targets {:#x}, which is not an instruction start",
                    insn.at,
                    insn.len,
                    to
                );
            }
            _ => {}
        }
    }
}

fn tight_byte_scan_loop_uses_short_rel8_jumps_on_x86_64() {
    let program = compile_source(BYTE_SCAN_SOURCE);
    check_all_targets(&program);

    for_x86_64_elf(&program, |executable, parts, found| {
        let code_end = code_end_offset(executable, parts);
        assert_all_branch_targets_valid(found, code_end);

        let loaded = elf_loaded_address(executable);
        let names: Vec<String> = program.functions.iter().map(|f| f.name.clone()).collect();
        let map = smith::target::map(&names, parts);

        // Collect the byte ranges attributed to `scan_bytes` in the map (whether
        // standalone or inlined into its caller).
        let mut scan_ranges: Vec<(usize, usize)> = Vec::new();
        for line in map.lines() {
            let words: Vec<&str> = line.split(' ').collect();
            if words.len() == 5 && words[0] == "at" && words[4].ends_with(".scan_bytes") {
                let addr = u64::from_str_radix(words[1].strip_prefix("0x").unwrap(), 16).unwrap();
                let size: u64 = words[2].parse().unwrap();
                let from = (addr - loaded) as usize;
                scan_ranges.push((from, from + size as usize));
            }
        }
        assert!(
            !scan_ranges.is_empty(),
            "expected scan_bytes `at` runs in x86-64 map:\n{map}"
        );
        let in_scan = |at: usize| scan_ranges.iter().any(|&(a, b)| at >= a && at < b);

        let mut short_jmps = 0usize;
        let mut short_jccs = 0usize;
        let mut long_branches = 0usize;
        let mut has_back_edge = false;
        let mut has_forward_skip = false;
        for insn in found.iter().filter(|i| i.at < code_end && in_scan(i.at)) {
            match insn.kind {
                Kind::Jump(target) => {
                    if insn.len == 2 {
                        assert_eq!(executable[insn.at], 0xeb, "expected 0xEB for 2-byte jmp");
                        short_jmps += 1;
                        if target < insn.at {
                            has_back_edge = true;
                        }
                    } else if in_scan(target) {
                        long_branches += 1;
                    }
                }
                Kind::Branch(target) => {
                    if insn.len == 2 {
                        assert!(
                            (0x70..=0x7f).contains(&executable[insn.at]),
                            "expected 0x70..=0x7F for 2-byte jcc, got {:#x}",
                            executable[insn.at]
                        );
                        short_jccs += 1;
                        if target > insn.at {
                            has_forward_skip = true;
                        } else if target < insn.at {
                            has_back_edge = true;
                        }
                    } else if in_scan(target) {
                        long_branches += 1;
                    }
                }
                _ => {}
            }
        }

        assert!(
            short_jmps >= 1,
            "expected at least one 2-byte jmp rel8 in scan_bytes"
        );
        assert!(
            short_jccs >= 1,
            "expected at least one 2-byte jcc rel8 in scan_bytes"
        );
        assert_eq!(
            long_branches, 0,
            "tight byte-scan loop body should encode its internal branches as rel8, not rel32"
        );
        assert!(has_back_edge, "expected a backward rel8 loop back-edge");
        assert!(has_forward_skip, "expected a forward rel8 conditional skip");

        let saved_bytes = 3 * short_jmps + 4 * short_jccs;
        assert!(
            saved_bytes >= 10,
            "expected meaningful code size savings from rel8 relaxation, got {saved_bytes} bytes"
        );
    });
}

/// Builds a scalar program containing loops and forward branches whose bodies
/// span right around the `-128..=127` byte boundary (both under and over 128
/// bytes), including inner short branches inside an outer branch near the
/// boundary so iterative relaxation converges across passes.
fn boundary_program() -> scalar::Program {
    let mut b = Builder::new();
    let i64_ty = Type::Int(Bits::B64);

    // Emit a chain of loops with increasing body sizes, each with an inner
    // conditional skip, so some back-edges and forward skips sit at -128..=127,
    // some just past -129/+128, and some cross the boundary only after inner
    // branches shrink.
    let mut acc = b.int(Bits::B64, 1);
    for body_ops in [2usize, 10, 14, 15, 16, 17, 18, 22, 30] {
        let (head, head_params) = b.block(&[i64_ty, i64_ty]);
        let (body, _) = b.block(&[]);
        let (skip_taken, _) = b.block(&[]);
        let (skip_join, skip_params) = b.block(&[i64_ty]);
        let (after, after_params) = b.block(&[i64_ty]);

        let zero = b.int(Bits::B64, 0);
        b.jump(head, vec![zero, acc]);

        b.at(head);
        let idx = head_params[0];
        let cur = head_params[1];
        let limit = b.int(Bits::B64, 3);
        let done = b.compare(Compare::LessU, idx, limit);
        b.switch(done, vec![(after, vec![cur]), (body, vec![])]);

        b.at(body);
        let one = b.int(Bits::B64, 1);
        let odd = b.binary(Binary::And, idx, one);
        let is_odd = b.compare(Compare::Equal, odd, one);
        b.switch(is_odd, vec![(skip_join, vec![cur]), (skip_taken, vec![])]);

        b.at(skip_taken);
        let bump = b.int(Bits::B64, 7);
        let bumped = b.binary(Binary::Add, cur, bump);
        b.jump(skip_join, vec![bumped]);

        b.at(skip_join);
        let mut v = skip_params[0];
        for step in 0..body_ops {
            let c = b.int(Bits::B64, (step as u64) * 3 + 5);
            v = b.binary(Binary::Xor, v, c);
            v = b.binary(Binary::Add, v, one);
        }
        let next_idx = b.binary(Binary::Add, idx, one);
        b.jump(head, vec![next_idx, v]);

        b.at(after);
        acc = after_params[0];
    }

    write_all(&mut b, &[i64_ty], &[acc]);
    b.ret(vec![]);
    scalar::Program {
        functions: vec![b.finish(&[])],
        main: 0,
        data: vec![],
    }
}

fn mixed_short_and_long_branches_around_128_byte_boundary_resolve_and_run() {
    let program = boundary_program();
    check_all_targets(&program);

    for_x86_64_elf(&program, |executable, parts, found| {
        let code_end = code_end_offset(executable, parts);
        assert_all_branch_targets_valid(found, code_end);

        let mut short_count = 0usize;
        let mut long_count = 0usize;
        for insn in found.iter().filter(|i| i.at < code_end) {
            match insn.kind {
                Kind::Jump(_) | Kind::Branch(_) => {
                    if insn.len == 2 {
                        short_count += 1;
                    } else {
                        long_count += 1;
                    }
                }
                _ => {}
            }
        }
        assert!(
            short_count > 0 && long_count > 0,
            "expected mixed short ({short_count}) and long ({long_count}) branches across the 128-byte boundary"
        );
    });
}

fn jump_tables_data_loads_and_calls_mixed_with_short_jumps_match_evaluator() {
    let program = compile_source(MIXED_TABLES_DATA_CALLS_SOURCE);
    check_all_targets(&program);

    for_x86_64_elf(&program, |executable, parts, found| {
        let code_end = code_end_offset(executable, parts);
        assert_all_branch_targets_valid(found, code_end);

        let code_insns = || found.iter().filter(|i| i.at < code_end);
        let has_indirect = code_insns().any(|i| i.kind == Kind::Indirect);
        let has_call = code_insns().any(|i| i.kind == Kind::Call);
        let has_short = code_insns()
            .any(|i| matches!(i.kind, Kind::Jump(_) | Kind::Branch(_)) && i.len == 2);
        assert!(
            has_indirect,
            "expected a jump-table indirect jump in mixed program"
        );
        assert!(has_call, "expected a call instruction in mixed program");
        assert!(
            has_short,
            "expected short rel8 jumps alongside jump tables and calls"
        );
    });
}

fn assert_map_matches_instructions(program: &scalar::Program) {
    for_x86_64_elf(program, |executable, parts, found| {
        let code_end = code_end_offset(executable, parts);
        assert_all_branch_targets_valid(found, code_end);

        let loaded = elf_loaded_address(executable);
        let code_insns: Vec<&machine_code::Instruction> =
            found.iter().filter(|i| i.at < code_end).collect();
        let starts: HashSet<usize> = code_insns.iter().map(|i| i.at).collect();
        let ends: HashSet<usize> = code_insns.iter().map(|i| i.at + i.len).collect();
        let decoded_end = code_insns.last().map_or(0, |i| i.at + i.len);

        for part in parts {
            let p_from = (part.address - loaded) as usize;
            let p_to = p_from + part.size as usize;
            if p_to > decoded_end {
                break;
            }
            assert!(
                starts.contains(&p_from),
                "part starts inside instruction at {p_from:#x}"
            );
            assert!(
                ends.contains(&p_to),
                "part ends inside instruction at {p_to:#x}"
            );
            if !part.at.is_empty() {
                let mut next = part.address;
                for run in &part.at {
                    assert_eq!(run.address, next, "gap or overlap in at runs");
                    assert!(run.size > 0, "zero-sized at run");
                    let r_from = (run.address - loaded) as usize;
                    let r_to = r_from + run.size as usize;
                    assert!(
                        starts.contains(&r_from),
                        "at run starts inside instruction at {r_from:#x}"
                    );
                    assert!(
                        ends.contains(&r_to),
                        "at run ends inside instruction at {r_to:#x}"
                    );
                    next = run.address + run.size;
                }
                assert_eq!(next, part.address + part.size, "at runs do not cover part");
            }
        }
    });
}

fn map_at_entries_remain_exact_instruction_boundaries_after_branch_relaxation() {
    for source in [BYTE_SCAN_SOURCE, MIXED_TABLES_DATA_CALLS_SOURCE] {
        let program = compile_source(source);
        assert_map_matches_instructions(&program);
    }
}

fn generated_programs_resolve_all_x86_64_branches_to_instruction_boundaries() {
    generate::check(1459, 10, programs::program, |case| {
        if case.mistake.is_some() {
            return;
        }
        let program = scalar::passes(&lower(&case.source).expect("generated program lowers"));
        assert_map_matches_instructions(&program);
    });
}
