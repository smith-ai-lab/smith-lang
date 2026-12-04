//! If-conversion of small pure, non-trapping `if/else` diamonds into
//! `Op::Choose`, lowering to `cmov` on x86-64 and `csel` on arm64.

use smith::scalar::{self, End, Op};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::aarch64;
use crate::generate::{self, Gen};
use crate::machine_code::{self, Kind, Machine};
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "small_if_else_diamond_in_loop_emits_cmov_on_x64_and_csel_on_arm64_without_branch",
        small_if_else_diamond_in_loop_emits_cmov_on_x64_and_csel_on_arm64_without_branch,
    ),
    (
        "guarded_load_division_and_effects_are_never_if_converted_and_never_trap",
        guarded_load_division_and_effects_are_never_if_converted_and_never_trap,
    ),
    (
        "nested_and_sequential_if_else_match_evaluator_across_arm64_and_scalar",
        nested_and_sequential_if_else_match_evaluator_across_arm64_and_scalar,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "diamond_loop_and_guarded_load_run_identically_on_host_target",
        diamond_loop_and_guarded_load_run_identically_on_host_target,
    ),
    (
        "nested_and_sequential_if_else_match_evaluator_on_host_target",
        nested_and_sequential_if_else_match_evaluator_on_host_target,
    ),
];

/// A unique loop bound used to locate `step`'s loop in compiled ELF binaries.
const BOUND: i64 = 137;

/// A loop whose body computes `if next > pos { next - pos } else { 6 + next - pos }`.
const DIAMOND_LOOP: &str = "\
use std.console (Console, print)
use std.int (wrapping_add)

fn step(n: 0..1000) -> i64 {
  mut acc: i64 = 0
  mut pos: 0..6 = 0
  loop i in 0..n {
    next: 0..6 = (i * 5 + 3) % 6
    d: i64 = if next > pos { next - pos } else { 6 + next - pos }
    acc = wrapping_add(acc, d)
    pos = next
  }
  acc
}

fn main() <Console, Alloc> {
  print(\"{step(137)}\")
}
";

const GUARDED_PROGRAM: &str = "\
use std.console (Console, print)

fn read_or_zero(xs: List[i64], i: u64) -> i64 {
  if i < xs.size { xs[i] } else { 0 }
}

fn div_or_zero(x: u64, d: u64) -> u64 {
  if d != 0 { x / d } else { 0 }
}

fn maybe_print(x: 0..1000) -> i64 <Console> {
  if x > 0 {
    print(\"hit\")
    x + 1
  } else {
    0
  }
}

fn main() <Console, Alloc> {
  xs: List[i64] = [10, 20, 30]
  a = read_or_zero(xs, 1)
  b = read_or_zero(xs, 3)
  c = read_or_zero(xs, 1000000)
  d = div_or_zero(42, 6)
  e = div_or_zero(42, 0)
  f = maybe_print(0)
  g = maybe_print(5)
  print(\"{a} {b} {c} {d} {e} {f} {g}\")
}
";

/// Finds the loop bounded by a backward jump or branch that contains `number`
/// as an immediate operand, returning `(machine, conditional_moves, branches)`.
fn loop_cmov_and_branches(file: &[u8], number: i64) -> Option<(Machine, usize, usize)> {
    let (machine, found) = machine_code::instructions(file)?;
    let holds_number = |i: &machine_code::Instruction| match machine {
        Machine::X86_64 => i.immediate == Some(number),
        Machine::Arm64 => {
            let w = u32::from_le_bytes(file[i.at..i.at + 4].try_into().unwrap());
            // `movz xd/wd, #imm16`
            (w & 0x7f80_0000) == 0x5280_0000 && i64::from((w >> 5) & 0xffff) == number
        }
    };
    let anchor = found.iter().find(|i| holds_number(i))?.at;
    let (from, to) = found
        .iter()
        .filter_map(|i| match i.kind {
            Kind::Jump(to) | Kind::Branch(to) if to <= anchor && anchor <= i.at => Some((to, i.at)),
            _ => None,
        })
        .min_by_key(|&(from, to)| to - from)?;
    let in_loop = |i: &machine_code::Instruction| from <= i.at && i.at <= to;
    let cmovs = found
        .iter()
        .filter(|i| in_loop(i) && i.kind == Kind::ConditionalMove)
        .count();
    let branches = found
        .iter()
        .filter(|i| in_loop(i) && matches!(i.kind, Kind::Branch(_)))
        .count();
    Some((machine, cmovs, branches))
}

fn small_if_else_diamond_in_loop_emits_cmov_on_x64_and_csel_on_arm64_without_branch() {
    let raw = lower(DIAMOND_LOOP.as_bytes()).expect("lowers");
    let expected = scalar::run(&raw);
    let optimized = scalar::passes(&raw);
    assert_eq!(scalar::run(&optimized), expected);

    let mut checked_x64 = 0;
    let mut checked_arm64 = 0;
    for &target in Target::ALL {
        let bytes = compile(DIAMOND_LOOP.as_bytes(), target).expect("compiles");
        if let Some((machine, cmovs, branches)) = loop_cmov_and_branches(&bytes, BOUND) {
            assert!(
                cmovs >= 1,
                "expected at least one conditional move in loop on {machine:?}, got {cmovs}"
            );
            assert!(
                branches <= 1,
                "expected no conditional branch on if/else diamond in loop on {machine:?} (only loop exit), got {branches} branches"
            );
            match machine {
                Machine::X86_64 => checked_x64 += 1,
                Machine::Arm64 => checked_arm64 += 1,
            }
        }
        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, expected.status);
            assert_eq!(ran.stdout, expected.stdout);
        }
    }
    assert!(checked_x64 > 0, "no x86-64 ELF target checked");
    assert!(checked_arm64 > 0, "no arm64 ELF target checked");
}

fn guarded_load_division_and_effects_are_never_if_converted_and_never_trap() {
    let raw = lower(GUARDED_PROGRAM.as_bytes()).expect("lowers");
    let expected = scalar::run(&raw);
    assert_eq!(expected.status, 0);
    assert_eq!(
        String::from_utf8(expected.stdout.clone()).unwrap(),
        "hit\n20 0 0 7 0 0 6\n"
    );

    let optimized = scalar::passes(&raw);
    assert_eq!(scalar::run(&optimized), expected);

    // Guarded loads, divisions, and effectful arms must remain behind branches.
    let has_switch = optimized
        .functions
        .iter()
        .any(|f| f.blocks.iter().any(|b| matches!(b.end, End::Switch { .. })));
    assert!(has_switch, "guarded load/div/effect must retain branches");

    let mut ran_arm64 = 0;
    for &target in Target::ALL {
        let bytes = compile(GUARDED_PROGRAM.as_bytes(), target).expect("compiles");
        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, expected.status);
            assert_eq!(ran.stdout, expected.stdout);
            ran_arm64 += 1;
        }
    }
    assert!(ran_arm64 > 0, "no arm64 executable ran");
}

fn diamond_loop_and_guarded_load_run_identically_on_host_target() {
    let runnable = targets::runnable();
    for source in [DIAMOND_LOOP, GUARDED_PROGRAM] {
        let raw = lower(source.as_bytes()).expect("lowers");
        let expected = scalar::run(&raw);
        for &target in &runnable {
            targets::runs_as(source.as_bytes(), target, &expected);
        }
    }
}

#[derive(Debug, Clone)]
enum Expr {
    Var(usize),
    Const(i64),
    Add(Box<Expr>, Box<Expr>),
    Sub(Box<Expr>, Box<Expr>),
    If {
        lhs: usize,
        op: &'static str,
        rhs: usize,
        then: Box<Expr>,
        els: Box<Expr>,
    },
}

fn gen_expr(g: &mut Gen, vars: usize, depth: usize) -> Expr {
    if depth == 0 || g.one_in(4) {
        if g.one_in(2) {
            Expr::Var(g.below(vars))
        } else {
            Expr::Const((g.below(21) as i64) - 10)
        }
    } else {
        match g.below(4) {
            0 => Expr::Add(
                Box::new(gen_expr(g, vars, depth - 1)),
                Box::new(gen_expr(g, vars, depth - 1)),
            ),
            1 => Expr::Sub(
                Box::new(gen_expr(g, vars, depth - 1)),
                Box::new(gen_expr(g, vars, depth - 1)),
            ),
            _ => {
                let op = *g.pick(&["<", "<=", ">", ">=", "==", "!="]);
                Expr::If {
                    lhs: g.below(vars),
                    op,
                    rhs: g.below(vars),
                    then: Box::new(gen_expr(g, vars, depth - 1)),
                    els: Box::new(gen_expr(g, vars, depth - 1)),
                }
            }
        }
    }
}

fn render_expr(e: &Expr) -> String {
    match e {
        Expr::Var(i) => format!("v{i}"),
        Expr::Const(n) => format!("{n}"),
        Expr::Add(a, b) => format!("wrapping_add({}, {})", render_expr(a), render_expr(b)),
        Expr::Sub(a, b) => format!("wrapping_sub({}, {})", render_expr(a), render_expr(b)),
        Expr::If {
            lhs,
            op,
            rhs,
            then,
            els,
        } => format!(
            "(if v{lhs} {op} v{rhs} {{ {} }} else {{ {} }})",
            render_expr(then),
            render_expr(els)
        ),
    }
}

#[derive(Debug, Clone)]
struct IfProgram {
    init: [i64; 4],
    steps: Vec<(usize, Expr)>,
    rounds: i64,
}

fn gen_if_program(g: &mut Gen) -> IfProgram {
    let init = [
        (g.below(21) as i64) - 10,
        (g.below(21) as i64) - 10,
        (g.below(21) as i64) - 10,
        (g.below(21) as i64) - 10,
    ];
    let count = 2 + g.below(3);
    let steps = (0..count).map(|k| (k % 4, gen_expr(g, 4, 2))).collect();
    let rounds = 1 + g.below(5) as i64;
    IfProgram {
        init,
        steps,
        rounds,
    }
}

fn render_if_program(p: &IfProgram) -> String {
    let mut body = String::new();
    for (i, &val) in p.init.iter().enumerate() {
        body.push_str(&format!("  mut v{i}: i64 = {val}\n"));
    }
    body.push_str(&format!("  loop r in 0..{} {{\n", p.rounds));
    for (target, expr) in &p.steps {
        body.push_str(&format!("    v{target} = {}\n", render_expr(expr)));
    }
    body.push_str("  }\n");
    format!(
        "use std.console (Console, print)\nuse std.int (wrapping_add, wrapping_sub)\n\nfn main() <Console, Alloc> {{\n{body}  print(\"{{v0}} {{v1}} {{v2}} {{v3}}\")\n}}\n"
    )
}

fn nested_and_sequential_if_else_match_evaluator_across_arm64_and_scalar() {
    generate::check(1455, 12, gen_if_program, |p| {
        let source = render_if_program(p);
        let raw = lower(source.as_bytes()).expect("lowers");
        let expected = scalar::run(&raw);
        let optimized = scalar::passes(&raw);
        assert_eq!(
            scalar::run(&optimized),
            expected,
            "optimized scalar differs from raw for:\n{source}"
        );
        scalar::check(&optimized).expect("optimized scalar is well-formed");

        let has_choose = optimized.functions.iter().any(|f| {
            f.blocks.iter().any(|b| {
                b.instructions
                    .iter()
                    .any(|i| matches!(i.op, Op::Choose { .. }))
            })
        });
        for &target in Target::ALL {
            let bytes = compile(source.as_bytes(), target).expect("compiles");
            if aarch64::is_executable(&bytes) {
                let ran = aarch64::run(&bytes);
                assert_eq!(ran.status, expected.status);
                assert_eq!(ran.stdout, expected.stdout);
            }
            if has_choose
                && let Some((Machine::X86_64, found)) = machine_code::instructions(&bytes)
            {
                assert!(
                    found.iter().any(|i| i.kind == Kind::ConditionalMove),
                    "expected cmov in x86-64 binary when scalar IR has Op::Choose"
                );
            }
        }
    });
}

fn nested_and_sequential_if_else_match_evaluator_on_host_target() {
    let runnable = targets::runnable();
    generate::check(1456, 8, gen_if_program, |p| {
        let source = render_if_program(p);
        let raw = lower(source.as_bytes()).expect("lowers");
        let expected = scalar::run(&raw);
        for &target in &runnable {
            targets::runs_as(source.as_bytes(), target, &expected);
        }
    });
}
