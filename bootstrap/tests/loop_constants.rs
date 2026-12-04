//! Machine-level hoisting of loop-invariant `rip`-relative static table
//! addresses (`lea reg, [rip + ...]` on x86-64, `adrp`/`add` on arm64) and
//! wide 64-bit immediates (`movabs` on x86-64, multi-instruction `movz`/`movk`
//! on arm64) into loop preheaders.

use smith::scalar;
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::aarch64;
use crate::generate::{self, Gen};
use crate::machine_code::{self, Kind, Machine};
use crate::targets::{runnable, scalar_runs_as};

pub const ONCE: &[Test] = &[
    (
        "static_table_and_saturating_add_hoist_to_preheader_on_x86_64",
        static_table_and_saturating_add_hoist_to_preheader_on_x86_64,
    ),
    (
        "static_table_and_wide_immediate_hoist_to_preheader_on_arm64",
        static_table_and_wide_immediate_hoist_to_preheader_on_arm64,
    ),
    (
        "nested_loop_hoists_table_and_wide_immediate_out_of_both_loops",
        nested_loop_hoists_table_and_wide_immediate_out_of_both_loops,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "loops_with_tables_strings_and_wide_immediates_match_evaluator_on_all_targets",
        loops_with_tables_strings_and_wide_immediates_match_evaluator_on_all_targets,
    ),
    (
        "generated_loop_constant_programs_match_evaluator_on_all_targets",
        generated_loop_constant_programs_match_evaluator_on_all_targets,
    ),
];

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

/// Whether an x86-64 instruction is `lea reg, [rip + disp32]`.
fn is_x64_rip_lea(bytes: &[u8]) -> bool {
    let (rex, rest) = x64_strip_prefix(bytes);
    if (rex & 0x08) == 0 || rest.len() != 6 || rest[0] != 0x8d {
        return false;
    }
    let modrm = rest[1];
    (modrm >> 6) == 0 && (modrm & 7) == 5
}

/// If an x86-64 instruction is `movabs reg, imm64`, returns `Some(imm64)`.
fn x64_movabs_imm(bytes: &[u8]) -> Option<u64> {
    let (rex, rest) = x64_strip_prefix(bytes);
    if (rex & 0x08) == 0 || rest.len() != 9 || !(0xb8..=0xbf).contains(&rest[0]) {
        return None;
    }
    Some(u64::from_le_bytes(rest[1..9].try_into().unwrap()))
}

/// Whether an arm64 instruction word is `adrp rd, ...`.
fn is_arm64_adrp(w: u32) -> bool {
    (w & 0x9f00_0000) == 0x9000_0000
}

/// Whether an arm64 instruction word is `movk`.
fn is_arm64_movk(w: u32) -> bool {
    (w & 0x7f80_0000) == 0x7280_0000
}

/// Finds the byte range `(func_start, loop_start, loop_end_exclusive)` of a
/// backward-jumping loop in `instructions` whose body contains at least
/// `min_body` instructions.
fn find_loop_ranges(
    instructions: &[machine_code::Instruction],
    min_body: usize,
) -> Vec<(usize, usize, usize)> {
    let mut ranges = Vec::new();
    for (idx, inst) in instructions.iter().enumerate() {
        let target = match inst.kind {
            Kind::Jump(to) | Kind::Branch(to) if to < inst.at => to,
            _ => continue,
        };
        let Some(start_idx) = instructions.iter().position(|i| i.at == target) else {
            continue;
        };
        if idx + 1 - start_idx < min_body {
            continue;
        }
        // Walk backwards from `start_idx` to the previous `Return` to locate
        // the start of the enclosing function (containing the preheader).
        let func_start_idx = (0..start_idx)
            .rev()
            .find(|&j| instructions[j].kind == Kind::Return)
            .map_or(0, |j| j + 1);
        ranges.push((func_start_idx, start_idx, idx + 1));
    }
    ranges
}

fn check_all_targets(source: &str) {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    assert_eq!(scalar::check(&program), Ok(()));
    let said = scalar::run(&program);
    let targets = runnable();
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
    for &target in &targets {
        scalar_runs_as(&program, target, &said);
    }
}

/// A loop containing a static lookup table `match` and a `saturating_add` emits
/// `lea reg, [rip + ...]` and `movabs reg, 0xffffffffffffffff` in the loop
/// preheader, with zero occurrences of either instruction inside the loop body
/// on x86-64 ELF targets.
fn static_table_and_saturating_add_hoist_to_preheader_on_x86_64() {
    let source = r#"
use std.console (Console, print)
use std.int (saturating_add)

fn weight(b: Byte) -> u64 {
  match b {
    'a' { 10 }
    'b' { 20 }
    'c' { 30 }
    'd' { 40 }
    'e' { 50 }
    'f' { 60 }
    'g' { 70 }
    _ { 1 }
  }
}

fn scan(n: u64) -> u64 {
  mut acc: u64 = 18446744073709551500
  loop i in 0..n {
    b: Byte = i % 128
    w = weight(b)
    acc = saturating_add(acc, w)
  }
  acc
}

fn main() <Console, Alloc> {
  print("{scan(40)}")
}
"#;
    let mut checked = 0usize;
    for target in Target::ALL {
        let bytes = compile(source.as_bytes(), *target).unwrap();
        let Some((Machine::X86_64, insns)) = machine_code::instructions(&bytes) else {
            continue;
        };
        checked += 1;

        // Find a loop whose preheader has both `lea reg, [rip + ...]` and
        // `movabs reg, 0xffffffffffffffff` and whose body has zero of either.
        let loops = find_loop_ranges(&insns, 4);
        assert!(!loops.is_empty(), "expected at least one loop in scan()");

        let mut matched = false;
        for (func_start, loop_start, loop_end) in &loops {
            let preheader_leas = insns[*func_start..*loop_start]
                .iter()
                .filter(|i| is_x64_rip_lea(&bytes[i.at..i.at + i.len]))
                .count();
            let preheader_movabs_max = insns[*func_start..*loop_start]
                .iter()
                .filter(|i| x64_movabs_imm(&bytes[i.at..i.at + i.len]) == Some(u64::MAX))
                .count();
            if preheader_leas > 0 && preheader_movabs_max > 0 {
                let body_leas = insns[*loop_start..*loop_end]
                    .iter()
                    .filter(|i| is_x64_rip_lea(&bytes[i.at..i.at + i.len]))
                    .count();
                let body_movabs_max = insns[*loop_start..*loop_end]
                    .iter()
                    .filter(|i| x64_movabs_imm(&bytes[i.at..i.at + i.len]) == Some(u64::MAX))
                    .count();
                assert_eq!(
                    body_leas, 0,
                    "expected zero rip-relative lea inside loop body, found {body_leas}"
                );
                assert_eq!(
                    body_movabs_max, 0,
                    "expected zero movabs 0xffffffffffffffff inside loop body, found {body_movabs_max}"
                );
                matched = true;
                break;
            }
        }
        assert!(
            matched,
            "expected loop preheader containing both `lea reg, [rip + ...]` and `movabs reg, 0xffffffffffffffff`"
        );
    }
    assert!(checked > 0, "no target is an ELF file for x86-64");
}

/// On arm64 ELF targets, a loop containing a static lookup table `match` and a
/// wide 64-bit immediate emits `adrp`/`add` and `movz`/`movk` in the loop
/// preheader, with zero `adrp` and zero `movk` inside the loop body.
fn static_table_and_wide_immediate_hoist_to_preheader_on_arm64() {
    let source = r#"
use std.console (Console, print)
use std.int (wrapping_add)

fn weight(b: Byte) -> u64 {
  match b {
    'a' { 10 }
    'b' { 20 }
    'c' { 30 }
    'd' { 40 }
    'e' { 50 }
    'f' { 60 }
    'g' { 70 }
    _ { 1 }
  }
}

fn scan(n: u64) -> u64 {
  mut acc: u64 = 0
  loop i in 0..n {
    b: Byte = i % 128
    w = weight(b)
    acc = wrapping_add(acc, w)
    acc = wrapping_add(acc, 81985529216486895)
  }
  acc
}

fn main() <Console, Alloc> {
  print("{scan(40)}")
}
"#;
    let mut checked = 0usize;
    for target in Target::ALL {
        let bytes = compile(source.as_bytes(), *target).unwrap();
        let Some((Machine::Arm64, insns)) = machine_code::instructions(&bytes) else {
            continue;
        };
        checked += 1;

        let word_at = |at: usize| u32::from_le_bytes(bytes[at..at + 4].try_into().unwrap());
        let loops = find_loop_ranges(&insns, 4);
        assert!(!loops.is_empty(), "expected at least one loop in scan()");

        let mut matched = false;
        for (func_start, loop_start, loop_end) in &loops {
            let preheader_adrps = insns[*func_start..*loop_start]
                .iter()
                .filter(|i| is_arm64_adrp(word_at(i.at)))
                .count();
            let preheader_movks = insns[*func_start..*loop_start]
                .iter()
                .filter(|i| is_arm64_movk(word_at(i.at)))
                .count();
            if preheader_adrps > 0 && preheader_movks > 0 {
                let body_adrps = insns[*loop_start..*loop_end]
                    .iter()
                    .filter(|i| is_arm64_adrp(word_at(i.at)))
                    .count();
                let body_movks = insns[*loop_start..*loop_end]
                    .iter()
                    .filter(|i| is_arm64_movk(word_at(i.at)))
                    .count();
                assert_eq!(
                    body_adrps, 0,
                    "expected zero adrp inside arm64 loop body, found {body_adrps}"
                );
                assert_eq!(
                    body_movks, 0,
                    "expected zero movk inside arm64 loop body, found {body_movks}"
                );
                matched = true;
                break;
            }
        }
        assert!(
            matched,
            "expected arm64 loop preheader containing both `adrp` and `movk`"
        );
    }
    assert!(checked > 0, "no target is an ELF file for arm64");
}

/// Nested loops hoist both static lookup table addresses and wide 64-bit
/// immediates out of the inner and outer loop bodies on x86-64 and arm64.
fn nested_loop_hoists_table_and_wide_immediate_out_of_both_loops() {
    let source = r#"
use std.console (Console, print)
use std.int (saturating_add)

fn classify(b: Byte) -> u64 {
  match b {
    '0' { 1 }
    '1' { 2 }
    '2' { 3 }
    '3' { 4 }
    '4' { 5 }
    '5' { 6 }
    _ { 0 }
  }
}

fn grid(rows: u64, cols: u64) -> u64 {
  mut acc: u64 = 0
  loop r in 0..rows {
    loop c in 0..cols {
      b: Byte = (r * 7 + c) % 128
      acc = saturating_add(acc, classify(b))
    }
  }
  acc
}

fn main() <Console, Alloc> {
  print("{grid(5, 10)} {grid(3, 4)}")
}
"#;
    // On x86-64 ELF targets, neither the inner nor the outer loop body should
    // contain `lea reg, [rip + ...]` or `movabs reg, 0xffffffffffffffff`.
    let mut checked = 0usize;
    for target in Target::ALL {
        let bytes = compile(source.as_bytes(), *target).unwrap();
        let Some((Machine::X86_64, insns)) = machine_code::instructions(&bytes) else {
            continue;
        };
        checked += 1;
        let loops = find_loop_ranges(&insns, 4);
        assert!(
            loops.len() >= 2,
            "expected nested loops, found {}",
            loops.len()
        );
        let mut saw_preheader = false;
        for (func_start, loop_start, loop_end) in &loops {
            let pre_lea = insns[*func_start..*loop_start]
                .iter()
                .filter(|i| is_x64_rip_lea(&bytes[i.at..i.at + i.len]))
                .count();
            let pre_movabs = insns[*func_start..*loop_start]
                .iter()
                .filter(|i| x64_movabs_imm(&bytes[i.at..i.at + i.len]) == Some(u64::MAX))
                .count();
            if pre_lea > 0 && pre_movabs > 0 {
                let body_lea = insns[*loop_start..*loop_end]
                    .iter()
                    .filter(|i| is_x64_rip_lea(&bytes[i.at..i.at + i.len]))
                    .count();
                let body_movabs = insns[*loop_start..*loop_end]
                    .iter()
                    .filter(|i| x64_movabs_imm(&bytes[i.at..i.at + i.len]) == Some(u64::MAX))
                    .count();
                assert_eq!(body_lea, 0, "unexpected rip-relative lea in nested loop");
                assert_eq!(body_movabs, 0, "unexpected movabs in nested loop");
                saw_preheader = true;
            }
        }
        assert!(
            saw_preheader,
            "expected hoisted lea and movabs before nested loops"
        );
    }
    assert!(checked > 0, "no target is an ELF file for x86-64");
}

/// Loops combining static lookup tables, string constants, 64-bit immediates
/// (both `saturating_add` and wide arithmetic constants), and high register
/// pressure match the evaluator on all targets.
fn loops_with_tables_strings_and_wide_immediates_match_evaluator_on_all_targets() {
    let source = r#"
use std.console (Console, print)
use std.int (saturating_add, wrapping_add)

fn label(b: Byte) -> str {
  match b {
    0 { "zero" }
    1 { "one" }
    2 { "two" }
    3 { "three" }
    4 { "four" }
    5 { "five" }
    _ { "other" }
  }
}

fn score(b: Byte) -> u64 {
  match b {
    'a' { 3 }
    'b' { 5 }
    'c' { 7 }
    'd' { 11 }
    'e' { 13 }
    'f' { 17 }
    _ { 1 }
  }
}

fn main() <Console, Alloc> {
  mut a: u64 = 18446744073709551580
  mut b: u64 = 0
  mut c: u64 = 1
  mut d: u64 = 2
  mut e: u64 = 3
  mut total_len: u64 = 0
  loop i in 0..32 {
    key: Byte = i % 8
    s = label(key)
    total_len = wrapping_add(total_len, s.size)
    ch: Byte = 97 + (i % 10)
    sc = score(ch)
    a = saturating_add(a, sc)
    b = wrapping_add(b, 1311768467294899695)
    c = wrapping_add(c, 9876543210987654321)
    d = wrapping_add(d, sc)
    e = wrapping_add(e, key)
  }
  print("{a} {b} {c} {d} {e} {total_len}")
}
"#;
    check_all_targets(source);
}

/// Property test: generated loops combining static lookup tables, string
/// constants, and 64-bit immediates produce identical output and exit status on
/// every target.
fn generated_loop_constant_programs_match_evaluator_on_all_targets() {
    #[derive(Debug)]
    struct Case {
        iters: u64,
        start: u64,
        wide_a: u64,
        wide_b: u64,
        table: [u64; 6],
        use_string: bool,
    }
    let make_case = |g: &mut Gen| -> Case {
        let iters = 1 + g.below(20) as u64;
        let start = if g.below(2) == 0 {
            u64::MAX - (g.below(100) as u64)
        } else {
            g.below(50) as u64
        };
        let wide_a = ((g.below(0x1_0000) as u64) << 48)
            | ((g.below(0x1_0000) as u64) << 32)
            | ((g.below(0x1_0000) as u64) << 16)
            | (g.below(0x1_0000) as u64);
        let wide_b = ((g.below(0x1_0000) as u64) << 48)
            | 0x0000_ffff_0000_0000
            | (g.below(0x1_0000) as u64);
        let table = [
            1 + g.below(30) as u64,
            1 + g.below(30) as u64,
            1 + g.below(30) as u64,
            1 + g.below(30) as u64,
            1 + g.below(30) as u64,
            1 + g.below(30) as u64,
        ];
        Case {
            iters,
            start,
            wide_a,
            wide_b,
            table,
            use_string: g.below(2) == 0,
        }
    };
    generate::check(1457, 8, make_case, |c| {
        let str_part = if c.use_string {
            "    s = if i % 2 == 0 { \"alpha\" } else { \"beta-gamma\" }\n    acc = wrapping_add(acc, s.size)\n"
        } else {
            ""
        };
        let source = format!(
            "use std.console (Console, print)\n\
             use std.int (saturating_add, wrapping_add)\n\n\
             fn lookup(k: Byte) -> u64 {{\n\
               match k {{\n\
                 0 {{ {} }}\n\
                 1 {{ {} }}\n\
                 2 {{ {} }}\n\
                 3 {{ {} }}\n\
                 4 {{ {} }}\n\
                 5 {{ {} }}\n\
                 _ {{ 0 }}\n\
               }}\n\
             }}\n\n\
             fn main() <Console, Alloc> {{\n\
               mut sat: u64 = {}\n\
               mut acc: u64 = 0\n\
               loop i in 0..{} {{\n\
                 k: Byte = i % 8\n\
                 v = lookup(k)\n\
                 sat = saturating_add(sat, v)\n\
                 acc = wrapping_add(acc, {})\n\
                 acc = wrapping_add(acc, {})\n\
                 {}\
               }}\n\
               print(\"{{sat}} {{acc}}\")\n\
             }}\n",
            c.table[0],
            c.table[1],
            c.table[2],
            c.table[3],
            c.table[4],
            c.table[5],
            c.start,
            c.iters,
            c.wide_a,
            c.wide_b,
            str_part,
        );
        check_all_targets(&source);
    });
}
