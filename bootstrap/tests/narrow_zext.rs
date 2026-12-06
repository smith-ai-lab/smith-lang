//! Redundant narrow (`B8`, `B16`, `B32`) zero-extension elimination on x86-64
//! and arm64: proves that intermediate `movzx` (x86-64) and `uxtb`/`uxth`
//! (arm64) instructions are omitted when arithmetic is proven non-wrapping or
//! only consumed by upper-bit-ignoring operations, while preserving exact
//! semantics across all targets for wrapping and edge-case integer arithmetic.

use smith::lower;
use smith::scalar::{self, Binary, Bits, Builder, Compare, Op, Type, Value};
use smith::target::{Part, Target};

use crate::Test;
use crate::aarch64;
use crate::generate::{self, Gen};
use crate::machine_code::{self, Machine};
use crate::targets::{runnable, scalar_runs_as};

pub const MACHINE: &[Test] = &[
    (
        "day2_step_expression_elides_redundant_zero_extensions_on_x86_64_and_arm64",
        day2_step_expression_elides_redundant_zero_extensions_on_x86_64_and_arm64,
    ),
    (
        "narrow_store_and_modular_chains_elide_zero_extensions_on_x86_64_and_arm64",
        narrow_store_and_modular_chains_elide_zero_extensions_on_x86_64_and_arm64,
    ),
    (
        "narrow_wrapping_and_edge_values_match_evaluator_across_all_targets",
        narrow_wrapping_and_edge_values_match_evaluator_across_all_targets,
    ),
    (
        "random_narrow_scalar_programs_match_evaluator_on_all_targets",
        random_narrow_scalar_programs_match_evaluator_on_all_targets,
    ),
    (
        "dead_less_u_zero_sub_branch_does_not_panic",
        dead_less_u_zero_sub_branch_does_not_panic,
    ),
];

const DAY2_PROVEN_RANGE_SOURCE: &str = r#"
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sum_steps(n: u64) -> u64 {
  mut cur: 0..6 = 0
  mut total: u64 = 0
  loop i in 0..n {
    next: 0..6 = wrapping_add(i, 1) % 6
    step: 1..7 = if next > cur { next - cur } else { 6 + next - cur }
    total = wrapping_add(total, step)
    cur = next
  }
  total
}

fn main() <Console, Alloc> {
  mut xs: List[u8] = []
  loop i in 0..48 { push(mut xs, i) }
  b = sum_steps(xs.size)
  print("{b}")
}
"#;

const DAY2_LOADED_LIST_SOURCE: &str = r#"
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sum_steps(xs: List[0..6]) -> u64 {
  mut cur: 0..6 = 0
  mut total: u64 = 0
  loop i in 0..xs.size {
    next = xs[i]
    step: 1..7 = if next > cur { next - cur } else { 6 + next - cur }
    total = wrapping_add(total, step)
    cur = next
  }
  total
}

fn main() <Console, Alloc> {
  mut xs: List[0..6] = []
  loop i in 0..48 {
    push(mut xs, (i * 5 + 1) % 6)
  }
  b = sum_steps(xs)
  print("{b}")
}
"#;

const MODULAR_STORE_CHAIN_SOURCE: &str = r#"
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul, wrapping_sub)
use std.list (push)

fn transform_bytes(bs: mut List[u8], ws: mut List[u16]) {
  loop i in 0..bs.size {
    if i < bs.size {
      a = bs[i]
      b = wrapping_add(a, 19)
      c = wrapping_mul(b, 3)
      d = wrapping_sub(c, a)
      bs[i] = d
    }
  }
  loop i in 0..ws.size {
    if i < ws.size {
      x = ws[i]
      y = wrapping_add(x, 40000)
      z = wrapping_sub(wrapping_mul(y, 5), x)
      ws[i] = z
    }
  }
}

fn main() <Console, Alloc> {
  mut bs: List[u8] = []
  mut ws: List[u16] = []
  loop i in 0..16 {
    push(mut bs, (i * 17) % 256)
    push(mut ws, (i * 4099) % 65536)
  }
  transform_bytes(mut bs, mut ws)
  mut s: u64 = 0
  loop i in 0..bs.size {
    s = wrapping_add(s, bs[i])
  }
  loop i in 0..ws.size {
    s = wrapping_add(s, ws[i])
  }
  print("{s}")
}
"#;

const EDGE_VALUES_SOURCE: &str = r#"
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul, wrapping_sub)
use std.list (push)

fn choose_both_wrap(a: u8, b: u8, flag: bool) -> u64 {
  x: u8 = if flag { wrapping_sub(a, b) } else { wrapping_add(a, b) }
  x
}

fn pass_u8(x: u8) -> u8 {
  wrapping_sub(x, 1)
}

fn classify_u8(x: u8) -> u64 {
  match x {
    0 { 10 }
    1 { 20 }
    127 { 30 }
    128 { 40 }
    255 { 50 }
    _ { x }
  }
}

fn exercise_u8(xs: List[u8]) -> u64 {
  mut acc: u64 = 0
  loop i in 0..xs.size {
    a = xs[i]
    loop j in 0..xs.size {
      b = xs[j]
      sub = wrapping_sub(a, b)
      add = wrapping_add(a, b)
      mul = wrapping_mul(a, b)
      if sub < add { acc = wrapping_add(acc, 1) }
      if sub == 255 { acc = wrapping_add(acc, 3) }
      acc = wrapping_add(acc, sub)
      acc = wrapping_add(acc, add)
      acc = wrapping_add(acc, mul)
      acc = wrapping_add(acc, classify_u8(sub))
      acc = wrapping_add(acc, pass_u8(sub))
      acc = wrapping_add(acc, choose_both_wrap(a, b, a < b))
      acc = wrapping_add(acc, choose_both_wrap(a, b, a >= b))
      d: 1..256 = if b == 0 { 1 } else { b }
      acc = wrapping_add(acc, sub / d)
      acc = wrapping_add(acc, add % d)
    }
  }
  acc
}

fn exercise_i8(xs: List[i8]) -> i64 {
  mut acc: i64 = 0
  loop i in 0..xs.size {
    a = xs[i]
    loop j in 0..xs.size {
      b = xs[j]
      sub = wrapping_sub(a, b)
      add = wrapping_add(a, b)
      mul = wrapping_mul(a, b)
      if sub < add { acc = wrapping_add(acc, 1) }
      acc = wrapping_add(acc, sub)
      acc = wrapping_add(acc, add)
      acc = wrapping_add(acc, mul)
    }
  }
  acc
}

fn exercise_u16(xs: List[u16]) -> u64 {
  mut acc: u64 = 0
  loop i in 0..xs.size {
    a = xs[i]
    loop j in 0..xs.size {
      b = xs[j]
      sub = wrapping_sub(a, b)
      add = wrapping_add(a, b)
      mul = wrapping_mul(a, b)
      if sub > add { acc = wrapping_add(acc, 2) }
      acc = wrapping_add(acc, sub)
      acc = wrapping_add(acc, add)
      acc = wrapping_add(acc, mul)
      d: 1..65536 = if b == 0 { 1 } else { b }
      acc = wrapping_add(acc, sub / d)
      acc = wrapping_add(acc, add % d)
    }
  }
  acc
}

fn exercise_i16(xs: List[i16]) -> i64 {
  mut acc: i64 = 0
  loop i in 0..xs.size {
    a = xs[i]
    loop j in 0..xs.size {
      b = xs[j]
      sub = wrapping_sub(a, b)
      add = wrapping_add(a, b)
      mul = wrapping_mul(a, b)
      if sub < add { acc = wrapping_add(acc, 1) }
      acc = wrapping_add(acc, sub)
      acc = wrapping_add(acc, add)
      acc = wrapping_add(acc, mul)
    }
  }
  acc
}

fn exercise_u32(xs: List[u32]) -> u64 {
  mut acc: u64 = 0
  loop i in 0..xs.size {
    a = xs[i]
    loop j in 0..xs.size {
      b = xs[j]
      sub = wrapping_sub(a, b)
      add = wrapping_add(a, b)
      mul = wrapping_mul(a, b)
      if sub < add { acc = wrapping_add(acc, 1) }
      acc = wrapping_add(acc, sub)
      acc = wrapping_add(acc, add)
      acc = wrapping_add(acc, mul)
    }
  }
  acc
}

fn exercise_i32(xs: List[i32]) -> i64 {
  mut acc: i64 = 0
  loop i in 0..xs.size {
    a = xs[i]
    loop j in 0..xs.size {
      b = xs[j]
      sub = wrapping_sub(a, b)
      add = wrapping_add(a, b)
      mul = wrapping_mul(a, b)
      if sub < add { acc = wrapping_add(acc, 1) }
      acc = wrapping_add(acc, sub)
      acc = wrapping_add(acc, add)
      acc = wrapping_add(acc, mul)
    }
  }
  acc
}

fn main() <Console, Alloc> {
  mut u8s: List[u8] = []
  push(mut u8s, 0)
  push(mut u8s, 1)
  push(mut u8s, 127)
  push(mut u8s, 128)
  push(mut u8s, 255)

  mut i8s: List[i8] = []
  push(mut i8s, -128)
  push(mut i8s, -1)
  push(mut i8s, 0)
  push(mut i8s, 1)
  push(mut i8s, 127)

  mut u16s: List[u16] = []
  push(mut u16s, 0)
  push(mut u16s, 1)
  push(mut u16s, 255)
  push(mut u16s, 32768)
  push(mut u16s, 65535)

  mut i16s: List[i16] = []
  push(mut i16s, -32768)
  push(mut i16s, -1)
  push(mut i16s, 0)
  push(mut i16s, 1)
  push(mut i16s, 32767)

  mut u32s: List[u32] = []
  push(mut u32s, 0)
  push(mut u32s, 1)
  push(mut u32s, 65535)
  push(mut u32s, 2147483648)
  push(mut u32s, 4294967295)

  mut i32s: List[i32] = []
  push(mut i32s, -2147483648)
  push(mut i32s, -1)
  push(mut i32s, 0)
  push(mut i32s, 1)
  push(mut i32s, 2147483647)

  r1 = exercise_u8(u8s)
  r2 = exercise_i8(i8s)
  r3 = exercise_u16(u16s)
  r4 = exercise_i16(i16s)
  r5 = exercise_u32(u32s)
  r6 = exercise_i32(i32s)
  print("{r1} {r2} {r3} {r4} {r5} {r6}")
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

fn elf_loaded_address(executable: &[u8]) -> u64 {
    let headers = u64::from_le_bytes(executable[0x20..0x28].try_into().unwrap()) as usize;
    u64::from_le_bytes(executable[headers + 16..headers + 24].try_into().unwrap())
}

/// Byte ranges in an ELF executable attributed to functions whose map name
/// ends with `suffix` (e.g. `".sum_steps"`).
fn function_ranges(
    program: &scalar::Program,
    executable: &[u8],
    parts: &[Part],
    suffix: &str,
) -> Vec<(usize, usize)> {
    let loaded = elf_loaded_address(executable);
    let names: Vec<String> = program.functions.iter().map(|f| f.name.clone()).collect();
    let map = smith::target::map(&names, parts);
    let mut ranges = Vec::new();
    for line in map.lines() {
        let words: Vec<&str> = line.split(' ').collect();
        if words.len() == 5 && words[0] == "at" && words[4].ends_with(suffix) {
            let addr = u64::from_str_radix(words[1].strip_prefix("0x").unwrap(), 16).unwrap();
            let size: u64 = words[2].parse().unwrap();
            let from = (addr - loaded) as usize;
            ranges.push((from, from + size as usize));
        }
    }
    assert!(
        !ranges.is_empty(),
        "expected `{suffix}` runs in map:\n{map}"
    );
    ranges
}

/// Counts register-to-register `movzx r32, r8` (`0f b6` with ModRM >= 0xc0)
/// and `movzx r32, r16` (`0f b7` with ModRM >= 0xc0) instructions in `ranges`,
/// excluding `setcc al; movzx eax, al` boolean materializations.
fn count_x86_reg_movzx(
    executable: &[u8],
    insns: &[machine_code::Instruction],
    ranges: &[(usize, usize)],
) -> usize {
    let in_ranges = |at: usize| ranges.iter().any(|&(a, b)| at >= a && at < b);
    let mut count = 0usize;
    let mut prev_setcc_al = false;
    for insn in insns {
        let bytes = &executable[insn.at..insn.at + insn.len];
        let is_setcc_al =
            bytes.len() == 3 && bytes[0] == 0x0f && (0x90..=0x9f).contains(&bytes[1]) && bytes[2] == 0xc0;
        if in_ranges(insn.at) {
            let mut i = 0;
            while i < bytes.len() && (0x40..=0x4f).contains(&bytes[i]) {
                i += 1;
            }
            if i + 2 < bytes.len()
                && bytes[i] == 0x0f
                && (bytes[i + 1] == 0xb6 || bytes[i + 1] == 0xb7)
                && bytes[i + 2] >= 0xc0
            {
                let is_truth_zext =
                    prev_setcc_al && bytes == [0x0f, 0xb6, 0xc0];
                if !is_truth_zext {
                    count += 1;
                }
            }
        }
        prev_setcc_al = is_setcc_al;
    }
    count
}

/// Counts `uxtb` (`0x5300_1c00`), `uxth` (`0x5300_3c00`), and immediate
/// `and #0xff` / `and #0xffff` instructions in `ranges` of an arm64 binary.
fn count_arm64_narrow_zext(executable: &[u8], ranges: &[(usize, usize)]) -> usize {
    let mut count = 0usize;
    for &(from, to) in ranges {
        let mut at = from;
        while at + 4 <= to {
            let word = u32::from_le_bytes(executable[at..at + 4].try_into().unwrap());
            let op = word & 0xffff_fc00;
            // `uxtb wd, wn` (0x5300_1c00), `uxth wd, wn` (0x5300_3c00),
            // `and xd, xn, #0xff` (0x9240_1c00), `and xd, xn, #0xffff` (0x9240_3c00).
            if matches!(op, 0x5300_1c00 | 0x5300_3c00 | 0x9240_1c00 | 0x9240_3c00) {
                count += 1;
            }
            at += 4;
        }
    }
    count
}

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

fn for_arm64_elf(program: &scalar::Program, mut check: impl FnMut(&[u8], &[Part])) {
    let mut checked = 0usize;
    for target in Target::ALL {
        let (executable, parts) = target.emit_parts(program);
        if !aarch64::is_executable(&executable) {
            continue;
        }
        checked += 1;
        check(&executable, &parts);
    }
    assert!(checked > 0, "no target in Target::ALL is an arm64 ELF");
}

fn day2_step_expression_elides_redundant_zero_extensions_on_x86_64_and_arm64() {
    // Case A: `next` is proven in `0..6` via `% 6`; zero `movzx`/`uxtb` remain.
    let proven = compile_source(DAY2_PROVEN_RANGE_SOURCE);
    check_all_targets(&proven);

    for_x86_64_elf(&proven, |x64_exe, x64_parts, x64_insns| {
        let x64_ranges = function_ranges(&proven, x64_exe, x64_parts, ".sum_steps");
        let x64_movzx = count_x86_reg_movzx(x64_exe, x64_insns, &x64_ranges);
        assert_eq!(
            x64_movzx, 0,
            "expected 0 register-to-register movzx in proven-range sum_steps on x86-64, got {x64_movzx}"
        );
    });

    for_arm64_elf(&proven, |arm_exe, arm_parts| {
        let arm_ranges = function_ranges(&proven, arm_exe, arm_parts, ".sum_steps");
        let arm_zext = count_arm64_narrow_zext(arm_exe, &arm_ranges);
        assert_eq!(
            arm_zext, 0,
            "expected 0 uxtb/uxth/and-mask in proven-range sum_steps on arm64, got {arm_zext}"
        );
    });

    // Case B: `next` is loaded from `List[0..6]`; intermediate `6 + next` and
    // guarded `next - cur` elide their extensions, leaving at most 1 extension
    // per iteration (up to 5 total across the 4x unrolled loop and scalar tail).
    let loaded = compile_source(DAY2_LOADED_LIST_SOURCE);
    check_all_targets(&loaded);

    for_x86_64_elf(&loaded, |x64_exe, x64_parts, x64_insns| {
        let x64_ranges = function_ranges(&loaded, x64_exe, x64_parts, ".sum_steps");
        let x64_movzx = count_x86_reg_movzx(x64_exe, x64_insns, &x64_ranges);
        assert!(
            x64_movzx <= 5,
            "expected at most 5 register-to-register movzx in loaded sum_steps on x86-64 (1 per unrolled lane + tail), got {x64_movzx}"
        );
    });

    for_arm64_elf(&loaded, |arm_exe, arm_parts| {
        let arm_ranges = function_ranges(&loaded, arm_exe, arm_parts, ".sum_steps");
        let arm_zext = count_arm64_narrow_zext(arm_exe, &arm_ranges);
        assert!(
            arm_zext <= 5,
            "expected at most 5 uxtb/uxth/and-mask in loaded sum_steps on arm64 (1 per unrolled lane + tail), got {arm_zext}"
        );
    });
}

fn narrow_store_and_modular_chains_elide_zero_extensions_on_x86_64_and_arm64() {
    let program = compile_source(MODULAR_STORE_CHAIN_SOURCE);
    check_all_targets(&program);

    for_x86_64_elf(&program, |x64_exe, x64_parts, x64_insns| {
        let x64_ranges = function_ranges(&program, x64_exe, x64_parts, ".transform_bytes");
        let x64_movzx = count_x86_reg_movzx(x64_exe, x64_insns, &x64_ranges);
        assert_eq!(
            x64_movzx, 0,
            "expected 0 register-to-register movzx in modular/store chain on x86-64, got {x64_movzx}"
        );
    });

    for_arm64_elf(&program, |arm_exe, arm_parts| {
        let arm_ranges = function_ranges(&program, arm_exe, arm_parts, ".transform_bytes");
        let arm_zext = count_arm64_narrow_zext(arm_exe, &arm_ranges);
        assert_eq!(
            arm_zext, 0,
            "expected 0 uxtb/uxth/and-mask in modular/store chain on arm64, got {arm_zext}"
        );
    });
}

fn narrow_wrapping_and_edge_values_match_evaluator_across_all_targets() {
    let program = compile_source(EDGE_VALUES_SOURCE);
    check_all_targets(&program);
}

/// Builds a small scalar program exercising random chains of narrow arithmetic,
/// comparisons, `Choose`, `Narrow`, `Widen`, `ShiftRight`, `DivU`/`RemU`, and
/// `Store`/`Load` over edge-case values, exiting with the low byte of the final
/// result.
fn gen_narrow_scalar_program(g: &mut Gen) -> scalar::Program {
    let bits = [Bits::B8, Bits::B16, Bits::B32][g.below(3)];
    let ty = Type::Int(bits);
    let mask = (1u64 << bits.count()) - 1;
    let edges: &[u64] = &[
        0,
        1,
        2,
        6,
        7,
        127,
        128,
        255,
        256,
        32767,
        32768,
        65535,
        0x7fff_ffff,
        0x8000_0000,
        0xffff_ffff,
    ];

    let mut b = Builder::new();
    let mut vals: Vec<Value> = Vec::new();
    // Seed 4 narrow values via a frame store+load so constants aren't folded
    // away before reaching the backends.
    let frame = b.emit(Op::Frame { bytes: 32 }, &[Type::Address])[0];
    for i in 0..4u64 {
        let raw = edges[g.below(edges.len())] & mask;
        let off = b.int(Bits::B64, i * 8);
        let addr = b.binary(Binary::Add, frame, off);
        let c = b.int(bits, raw);
        b.store(addr, c);
        let loaded = b.load(ty, addr);
        vals.push(loaded);
    }

    let steps = 8 + g.below(10);
    for _ in 0..steps {
        let a = vals[g.below(vals.len())];
        let rhs = vals[g.below(vals.len())];
        let next = match g.below(13) {
            0 => b.binary(Binary::Add, a, rhs),
            1 => b.binary(Binary::Sub, a, rhs),
            2 => b.binary(Binary::Mul, a, rhs),
            3 => b.binary(Binary::And, a, rhs),
            4 => b.binary(Binary::Or, a, rhs),
            5 => b.binary(Binary::Xor, a, rhs),
            6 => {
                let shift = b.int(Bits::B8, g.below(bits.count() as usize) as u64);
                b.binary(Binary::ShiftLeft, a, shift)
            }
            7 => {
                let shift = b.int(Bits::B8, g.below(bits.count() as usize) as u64);
                b.binary(Binary::ShiftRightU, a, shift)
            }
            8 => {
                let shift = b.int(Bits::B8, g.below(bits.count() as usize) as u64);
                b.binary(Binary::ShiftRightS, a, shift)
            }
            9 => {
                let one = b.int(bits, 1);
                let div = b.binary(Binary::Or, rhs, one);
                let op = if g.below(2) == 0 {
                    Binary::DivU
                } else {
                    Binary::RemU
                };
                b.binary(op, a, div)
            }
            10 => {
                let cmp_op = [Compare::Equal, Compare::LessU, Compare::LessS][g.below(3)];
                let cond = b.compare(cmp_op, a, rhs);
                let t = vals[g.below(vals.len())];
                let e = vals[g.below(vals.len())];
                b.choose(cond, t, e)
            }
            11 => {
                let signed = g.below(2) == 0;
                let wide = b.widen(signed, a, Bits::B64);
                let c = b.int(Bits::B64, 7);
                let sum = b.binary(Binary::Add, wide, c);
                b.narrow(sum, bits)
            }
            _ => {
                // Guarded-sub Choose pattern: `if rhs < a { a - rhs } else { rhs - a }`
                let cond = b.compare(Compare::LessU, rhs, a);
                let s1 = b.binary(Binary::Sub, a, rhs);
                let s2 = b.binary(Binary::Sub, rhs, a);
                b.choose(cond, s1, s2)
            }
        };
        vals.push(next);
    }

    // Fold all produced values into a single 64-bit accumulator and exit with
    // its low byte so every intermediate value affects the observable status.
    let mut acc = b.int(Bits::B64, 0);
    for v in vals {
        let w = b.widen(false, v, Bits::B64);
        let mul = b.int(Bits::B64, 31);
        let shifted = b.binary(Binary::Mul, acc, mul);
        acc = b.binary(Binary::Xor, shifted, w);
    }
    let status = b.narrow(acc, Bits::B8);
    b.exit(status);
    b.ret(vec![]);
    let f = b.finish(&[]);
    scalar::Program {
        functions: vec![f],
        main: 0,
        data: vec![],
    }
}

fn random_narrow_scalar_programs_match_evaluator_on_all_targets() {
    let seed = generate::run_seed();
    for case in 0..12u64 {
        let program = generate::sample(seed, case, gen_narrow_scalar_program);
        check_all_targets(&program);
    }
}

/// Regression test: a statically-dead `if b < 0u8 { x = 0u8 - b; y = x - 1u8 }`
/// branch must never produce an inverted interval `(1, 0)` or panic in
/// `scalar::narrow_info` when emitting code for any target.
fn dead_less_u_zero_sub_branch_does_not_panic() {
    let mut b = Builder::new();
    let frame = b.emit(Op::Frame { bytes: 8 }, &[Type::Address])[0];
    let init = b.int(Bits::B8, 5);
    b.store(frame, init);
    let val = b.load(Type::Int(Bits::B8), frame);
    let zero = b.int(Bits::B8, 0);
    let cond = b.compare(Compare::LessU, val, zero);

    let (else_blk, _) = b.block(&[]);
    let (then_blk, _) = b.block(&[]);
    let (join_blk, join_params) = b.block(&[Type::Int(Bits::B8)]);

    b.switch(cond, vec![(else_blk, vec![]), (then_blk, vec![])]);

    b.at(then_blk);
    let x = b.binary(Binary::Sub, zero, val);
    let one = b.int(Bits::B8, 1);
    let y = b.binary(Binary::Sub, x, one);
    b.jump(join_blk, vec![y]);

    b.at(else_blk);
    let ok = b.int(Bits::B8, 42);
    b.jump(join_blk, vec![ok]);

    b.at(join_blk);
    b.exit(join_params[0]);
    b.ret(vec![]);

    let f = b.finish(&[]);
    let program = scalar::Program {
        functions: vec![f],
        main: 0,
        data: vec![],
    };
    check_all_targets(&program);
}
