//! Loop rotation: verifies that top-tested counted and conditional loops rotate
//! to bottom-tested hot back-edges with zero unconditional `jmp`/`b` inside the
//! hot loop body on x86-64 and arm64, while preserving well-formedness,
//! WebAssembly structured control flow, and exact evaluator semantics across
//! nested loops, `break`, `return`, and `try`.

use smith::lower;
use smith::scalar;
use smith::target::{Named, Target, is_structured};

use crate::Test;
use crate::aarch64;
use crate::generate::{self, Gen};
use crate::machine_code::{self, Kind, Machine};
use crate::targets::{runnable, scalar_runs_as};

pub const ONCE: &[Test] = &[
    (
        "counted_and_conditional_loops_emit_bottom_tested_back_edge_without_unconditional_jump",
        counted_and_conditional_loops_emit_bottom_tested_back_edge_without_unconditional_jump,
    ),
    (
        "rotated_loops_and_exposed_diamonds_are_idempotent_under_remove",
        rotated_loops_and_exposed_diamonds_are_idempotent_under_remove,
    ),
];

pub const MACHINE: &[Test] = &[(
    "generated_nested_loops_with_break_return_and_try_match_evaluator_on_all_targets",
    generated_nested_loops_with_break_return_and_try_match_evaluator_on_all_targets,
)];

const COUNTED_SUM_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sink(v: u64) <Console, Alloc> {
  print("{v}")
}

fn sum_bytes(xs: List[u8]) -> u64 <Console, Alloc> {
  mut total: u64 = 0
  loop i in 0..xs.size {
    total = wrapping_add(total, xs[i])
  }
  sink(total)
  total
}

fn main() <Console, Alloc> {
  mut xs: List[u8] = []
  loop i in 0..32 {
    push(mut xs, i)
  }
  a = sum_bytes(xs)
  b = sum_bytes(xs)
  sink(wrapping_add(a, b))
}
"#;

const CONDITIONAL_SCAN_SOURCE: &str = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sink(v: u64) <Console, Alloc> {
  print("{v}")
}

fn scan_until_zero(xs: List[u8]) -> u64 <Console, Alloc> {
  mut i: u64 = 0
  mut total: u64 = 0
  loop decreases xs.size - i {
    if i >= xs.size { break }
    b = xs[i]
    if b == 0 { break }
    total = wrapping_add(total, b)
    i = i + 1
  }
  sink(total)
  total
}

fn main() <Console, Alloc> {
  mut xs: List[u8] = []
  loop i in 1..20 {
    push(mut xs, i)
  }
  push(mut xs, 0)
  push(mut xs, 99)
  a = scan_until_zero(xs)
  b = scan_until_zero(xs)
  sink(wrapping_add(a, b))
}
"#;

fn elf_loaded_address(elf: &[u8]) -> u64 {
    let headers = u64::from_le_bytes(elf[0x20..0x28].try_into().unwrap()) as usize;
    let offset = u64::from_le_bytes(elf[headers + 8..headers + 16].try_into().unwrap());
    let address = u64::from_le_bytes(elf[headers + 16..headers + 24].try_into().unwrap());
    address - offset
}

/// Checks that the named function in `source` emits a hot loop ending with a
/// conditional back-edge branch and zero unconditional `jmp`/`b` inside the
/// loop body on both x86-64 and arm64 ELF targets.
fn assert_bottom_tested_no_uncond_jump(source: &str, fn_suffix: &str, allow_exit_stub: bool) {
    let lowered = lower(source.as_bytes()).expect("source lowers");
    let program = scalar::passes(&lowered);
    scalar::check(&program).expect("rotated program is well-formed");
    for f in &program.functions {
        assert!(
            is_structured(f),
            "function `{}` lost structured control flow after loop rotation",
            f.name
        );
    }
    let fn_index = program
        .functions
        .iter()
        .position(|f| f.name.ends_with(fn_suffix))
        .unwrap_or_else(|| panic!("function `{fn_suffix}` not found"));

    let expected = scalar::run(&program);

    let mut checked_x64 = false;
    let mut checked_arm64 = false;
    for &target in Target::ALL {
        let (bytes, parts) = target.emit_parts(&program);
        let Some((machine, insts)) = machine_code::instructions(&bytes) else {
            continue;
        };
        let loaded = elf_loaded_address(&bytes);
        let part = parts
            .iter()
            .find(|p| matches!(p.named, Named::Function(i) if i == fn_index))
            .unwrap_or_else(|| panic!("part for `{fn_suffix}` missing on {target:?}"));
        let start = (part.address - loaded) as usize;
        let end = start + part.size as usize;
        let fn_insts: Vec<_> = insts
            .iter()
            .filter(|i| i.at >= start && i.at < end)
            .copied()
            .collect();

        // Find every backward conditional branch inside the function.
        let back_branches: Vec<(usize, usize)> = fn_insts
            .iter()
            .filter_map(|i| match i.kind {
                Kind::Branch(to) if to >= start && to < i.at => Some((to, i.at)),
                _ => None,
            })
            .collect();
        assert!(
            !back_branches.is_empty(),
            "expected a conditional back-edge branch in `{fn_suffix}` on {machine:?}; insts: {fn_insts:?}"
        );

        for (loop_start, loop_end) in back_branches {
            let uncond_jumps: Vec<_> = fn_insts
                .iter()
                .filter(|i| {
                    i.at >= loop_start
                        && i.at <= loop_end
                        && match i.kind {
                            Kind::Jump(to) => !allow_exit_stub || (to >= loop_start && to <= loop_end),
                            _ => false,
                        }
                })
                .collect();
            assert!(
                uncond_jumps.is_empty(),
                "found unconditional jump(s) {uncond_jumps:?} inside rotated loop body \
                 [{loop_start:#x}..={loop_end:#x}] of `{fn_suffix}` on {machine:?}"
            );
        }

        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, expected.status);
            assert_eq!(ran.stdout, expected.stdout);
        }

        match machine {
            Machine::X86_64 => checked_x64 = true,
            Machine::Arm64 => checked_arm64 = true,
        }
    }
    assert!(checked_x64, "no x86-64 ELF target was checked");
    assert!(checked_arm64, "no arm64 ELF target was checked");
}

fn counted_and_conditional_loops_emit_bottom_tested_back_edge_without_unconditional_jump() {
    assert_bottom_tested_no_uncond_jump(COUNTED_SUM_SOURCE, "sum_bytes", false);
    assert_bottom_tested_no_uncond_jump(CONDITIONAL_SCAN_SOURCE, "scan_until_zero", true);

    // Verify dynamic instruction count per iteration on arm64 for `sum_bytes`:
    // load + add + add + cmp + b.lo = 5 instructions per iteration (vs 6 with top-tested).
    let make = |n: usize| {
        format!(
            "use std.console (Console, print)\n\
             use std.int (wrapping_add)\n\
             use std.list (push)\n\
             fn sum_bytes(xs: List[u8]) -> u64 {{\n\
               mut total: u64 = 0\n\
               loop i in 0..xs.size {{\n\
                 total = wrapping_add(total, xs[i])\n\
               }}\n\
               total\n\
             }}\n\
             fn main() <Console, Alloc> {{\n\
               mut xs: List[u8] = []\n\
               loop i in 0..{n} {{ push(mut xs, (i % 251)) }}\n\
               mut acc: u64 = 0\n\
               loop r in 0..4 {{ acc = wrapping_add(acc, sum_bytes(xs)) }}\n\
               print(\"{{acc}}\")\n\
             }}\n"
        )
    };
    for &target in Target::ALL {
        let p1 = scalar::passes(&lower(make(40).as_bytes()).unwrap());
        let b1 = target.emit_parts(&p1).0;
        if !aarch64::is_executable(&b1) {
            continue;
        }
        let p2 = scalar::passes(&lower(make(56).as_bytes()).unwrap());
        let b2 = target.emit_parts(&p2).0;
        let r1 = aarch64::run(&b1);
        let r2 = aarch64::run(&b2);
        assert_eq!(r1.stdout, scalar::run(&p1).stdout);
        assert_eq!(r2.stdout, scalar::run(&p2).stdout);
        // 16 extra elements: 16 pushes (<= 8 insns each) + 4 * 16 sum_bytes iters (<= 6 insns each).
        let delta = r2.steps - r1.steps;
        assert!(
            delta <= 16 * 8 + 64 * 6 + 64,
            "rotated sum_bytes + push loop took too many arm64 instructions: delta={delta}"
        );
    }
}

#[derive(Clone, Debug)]
struct LoopCase {
    outer: usize,
    inner: usize,
    break_at: usize,
    return_at: usize,
    try_fail_at: usize,
    use_branch_latch: bool,
}

fn gen_case(g: &mut Gen) -> LoopCase {
    LoopCase {
        outer: g.below(6),
        inner: g.below(6),
        break_at: g.below(7),
        return_at: g.below(10),
        try_fail_at: g.below(10),
        use_branch_latch: g.below(2) == 1,
    }
}

fn render_case(c: &LoopCase) -> String {
    let inner_body = if c.use_branch_latch {
        "if (i + j) % 2 == 0 {\n\
               total = wrapping_add(total, i * 10 + j)\n\
             } else {\n\
               total = wrapping_add(total, j + 1)\n\
             }"
    } else {
        "total = wrapping_add(total, i * 10 + j)"
    };
    format!(
        "use std.console (Console, print)\n\
         use std.int (wrapping_add)\n\
         \n\
         fn step(v: 0..32, fail_at: 0..16) -> Result[u64, u64] {{\n\
           if v == fail_at {{ .err(v) }} else {{ .ok(v + 1) }}\n\
         }}\n\
         \n\
         fn run_nested(outer: 0..16, inner: 0..16, brk: 0..16, ret_at: 0..16, fail_at: 0..16) -> Result[u64, u64] {{\n\
           mut total: u64 = 0\n\
           loop i in 0..outer {{\n\
             if i == ret_at {{ return .ok(wrapping_add(total, 1000)) }}\n\
             loop j in 0..inner {{\n\
               if j == brk {{ break }}\n\
               v = try step(i + j, fail_at)\n\
               total = wrapping_add(total, v)\n\
               {inner_body}\n\
             }}\n\
             mut k: u64 = 0\n\
             loop decreases inner - k {{\n\
               if k >= inner {{ break }}\n\
               if k == brk {{ break }}\n\
               total = wrapping_add(total, k)\n\
               k = k + 1\n\
             }}\n\
           }}\n\
           .ok(total)\n\
         }}\n\
         \n\
         fn main() <Console, Alloc> {{\n\
           match run_nested({outer}, {inner}, {brk}, {ret}, {fail}) {{\n\
             .ok(v) {{ print(\"ok:{{v}}\") }}\n\
             .err(e) {{ print(\"err:{{e}}\") }}\n\
           }}\n\
         }}\n",
        outer = c.outer,
        inner = c.inner,
        brk = c.break_at,
        ret = c.return_at,
        fail = c.try_fail_at,
    )
}

fn generated_nested_loops_with_break_return_and_try_match_evaluator_on_all_targets() {
    let targets = runnable();
    // Explicit edge cases: 0 iterations, 1 iteration, early break, early return, early try err.
    let fixed = [
        LoopCase {
            outer: 0,
            inner: 4,
            break_at: 2,
            return_at: 9,
            try_fail_at: 9,
            use_branch_latch: false,
        },
        LoopCase {
            outer: 4,
            inner: 0,
            break_at: 2,
            return_at: 9,
            try_fail_at: 9,
            use_branch_latch: true,
        },
        LoopCase {
            outer: 1,
            inner: 1,
            break_at: 5,
            return_at: 5,
            try_fail_at: 5,
            use_branch_latch: false,
        },
    ];
    for case in &fixed {
        check_case(case, &targets);
    }
    generate::check(1515, 16, gen_case, |case| {
        check_case(case, &targets);
    });
}

fn check_case(case: &LoopCase, targets: &[Target]) {
    let source = render_case(case);
    let lowered = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!("lower failed for {case:?}:\n{source}\nerror: {e:?}");
    });
    let expected = scalar::run(&lowered);
    let passed = scalar::passes(&lowered);
    scalar::check(&passed).unwrap_or_else(|e| {
        panic!("wellformed check failed after rotation for {case:?}: {e:?}");
    });
    for f in &passed.functions {
        assert!(
            is_structured(f),
            "function `{}` lost structured control flow for {case:?}",
            f.name
        );
    }
    let after = scalar::run(&passed);
    assert_eq!(after.status, expected.status, "evaluator status mismatch for {case:?}");
    assert_eq!(after.stdout, expected.stdout, "evaluator stdout mismatch for {case:?}");

    for &target in targets {
        scalar_runs_as(&passed, target, &expected);
    }
    // Also verify on arm64 via the built-in aarch64 runner on ELF targets.
    for &target in Target::ALL {
        let (bytes, _) = target.emit_parts(&passed);
        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, expected.status, "arm64 status mismatch for {case:?}");
            assert_eq!(ran.stdout, expected.stdout, "arm64 stdout mismatch for {case:?}");
        }
    }
}

/// A branch whose arm holds a zero-trip loop (such as comparing two empty
/// strings) cannot be if-converted until loop rotation splits the header,
/// folds the entry guard, and drops the dead loop body. `scalar::remove` must
/// resolve the newly exposed diamond in the same pass so a second removal
/// makes a single walk and returns the exact same program without growing it.
fn rotated_loops_and_exposed_diamonds_are_idempotent_under_remove() {
    const EXPOSED_DIAMOND_SOURCE: &str = r#"use std.console (Console, print)
use std.list (push)

fn check(flag: bool) -> bool <Console> {
  res = if flag { "" == "" } else { false }
  if res { print("t") } else { print("f") }
  res
}

fn main() <Console, Alloc> {
  mut xs: List[u8] = []
  loop i in 0..3 {
    push(mut xs, i)
  }
  loop i in 0..xs.size {
    if check(xs[i] == 0) { print("z") }
  }
}
"#;
    for source in [
        EXPOSED_DIAMOND_SOURCE,
        COUNTED_SUM_SOURCE,
        CONDITIONAL_SCAN_SOURCE,
    ] {
        let lowered = lower(source.as_bytes()).expect("source lowers");
        let expected = scalar::run(&lowered);
        let once = scalar::passes(&lowered);
        scalar::check(&once).expect("rotated program is well-formed");
        let (twice, walks) = scalar::remove_counting(once.clone());
        assert_eq!(walks, 1, "second scalar::remove took {walks} walks");
        assert_eq!(twice, once, "scalar::remove is not idempotent");
        let size_once: usize = once.functions.iter().map(scalar::size).sum();
        let size_twice: usize = twice.functions.iter().map(scalar::size).sum();
        assert!(size_twice <= size_once);
        let ran = scalar::run(&once);
        assert_eq!(ran.status, expected.status);
        assert_eq!(ran.stdout, expected.stdout);
    }
}
