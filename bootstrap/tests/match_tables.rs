//! Constant-result and dense jump-table lowering for integer and `Byte`
//! `match` expressions:
//! - Constant-result `match`es (including multi-scalar `Option[0..6]` and
//!   ASCII classification) compile to a bounds check + static table load
//!   rather than a branch chain or jump table on x86-64 and arm64.
//! - Dense non-constant `match`es (6+ dense cases) lower to a jump table,
//!   with gaps and out-of-range values handled by the wildcard/default arm.
//! - Exhaustive `0..=255` byte checks and property tests over generated
//!   dense/sparse signed and unsigned integer `match`es agree with sequential
//!   comparison on all targets.

use smith::scalar::{self, Constant, End, Op};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;
use crate::aarch64;
use crate::generate::{self, Gen};
use crate::machine_code::{self, Kind, Machine};
use crate::numbers::{INTS, Int, value, with_header};
use crate::targets::{runnable, scalar_runs_as};

pub const ONCE: &[Test] = &[
    (
        "constant_byte_matches_lower_to_static_lookup_tables",
        constant_byte_matches_lower_to_static_lookup_tables,
    ),
    (
        "dense_non_constant_match_lowers_to_jump_table",
        dense_non_constant_match_lowers_to_jump_table,
    ),
    (
        "generated_integer_matches_agree_with_sequential_model_on_evaluator_and_arm64",
        generated_integer_matches_agree_with_sequential_model_on_evaluator_and_arm64,
    ),
    (
        "chained_constant_switches_preserve_ssa_dominance",
        chained_constant_switches_preserve_ssa_dominance,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "constant_and_jump_table_byte_matches_run_identically_for_all_256_bytes",
        constant_and_jump_table_byte_matches_run_identically_for_all_256_bytes,
    ),
    (
        "generated_integer_matches_agree_with_sequential_model_on_runnable_targets",
        generated_integer_matches_agree_with_sequential_model_on_runnable_targets,
    ),
];

const COLOR_PROGRAM: &str = "\
use std.console (Console, print)

fn color(b: Byte) -> Option[0..6] {
  match b {
    'r' { 0 }
    'o' { 1 }
    'y' { 2 }
    'g' { 3 }
    'b' { 4 }
    'v' { 5 }
    _ { .none }
  }
}

fn main() <Console, Alloc> {
  mut acc: 0..1_000_000_007 = 0
  loop i in 0..256 {
    b: Byte = i
    v: 0..7 = match color(b) {
      .some(n) { n + 1 }
      .none { 0 }
    }
    acc = (acc * 7 + v) % 1_000_000_007
  }
  print(\"{acc}\")
}
";

const ASCII_CLASS_PROGRAM: &str = "\
use std.console (Console, print)

fn is_space(b: Byte) -> bool {
  match b {
    ' ' { true }
    '\\t' { true }
    '\\n' { true }
    '\\r' { true }
    _ { false }
  }
}

fn is_vowel(b: Byte) -> bool {
  match b {
    'a' { true }
    'e' { true }
    'i' { true }
    'o' { true }
    'u' { true }
    'A' { true }
    'E' { true }
    'I' { true }
    'O' { true }
    'U' { true }
    _ { false }
  }
}

fn main() <Console, Alloc> {
  mut spaces: 0..1_000_000 = 0
  mut vowels: 0..1_000_000 = 0
  loop i in 0..256 {
    b: Byte = i
    if is_space(b) { spaces = (spaces + b + 1) % 1_000_000 }
    if is_vowel(b) { vowels = (vowels + b + 1) % 1_000_000 }
  }
  print(\"{spaces} {vowels}\")
}
";

const DENSE_JUMP_TABLE_PROGRAM: &str = "\
use std.console (Console, print)

fn step(b: Byte, acc: 0..1_000_000_007) -> u64 {
  match b {
    10 { acc + 3 }
    11 { acc * 2 + 1 }
    13 { acc + b }
    15 { acc * 3 + 7 }
    16 { acc + 19 }
    18 { acc * 5 + 2 }
    _ { acc + 1 }
  }
}

fn main() <Console, Alloc> {
  mut acc: 0..1_000_000_007 = 1
  loop i in 0..256 {
    b: Byte = i
    acc = step(b, acc) % 1_000_000_007
  }
  print(\"{acc}\")
}
";

fn arm64_executables(program: &scalar::Program) -> Vec<Vec<u8>> {
    Target::ALL
        .iter()
        .map(|t| t.emit(program))
        .filter(|bytes| aarch64::is_executable(bytes))
        .collect()
}

fn has_static_table_load(program: &scalar::Program) -> bool {
    program.functions.iter().any(|f| {
        let has_data = f
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i.op, Op::Constant(Constant::Data(_))));
        let has_load = f
            .blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i.op, Op::Load { .. }));
        has_data && has_load
    })
}

fn max_switch_arms(program: &scalar::Program) -> usize {
    program
        .functions
        .iter()
        .flat_map(|f| &f.blocks)
        .filter_map(|b| match &b.end {
            End::Switch { jumps, .. } => Some(jumps.len()),
            _ => None,
        })
        .max()
        .unwrap_or(0)
}

fn color_expected() -> String {
    let mut acc: u64 = 0;
    for b in 0u8..=255 {
        let v: u64 = match b {
            b'r' => 1,
            b'o' => 2,
            b'y' => 3,
            b'g' => 4,
            b'b' => 5,
            b'v' => 6,
            _ => 0,
        };
        acc = (acc * 7 + v) % 1_000_000_007;
    }
    format!("{acc}\n")
}

fn ascii_expected() -> String {
    let mut spaces: u64 = 0;
    let mut vowels: u64 = 0;
    for b in 0u8..=255 {
        if matches!(b, b' ' | b'\t' | b'\n' | b'\r') {
            spaces += u64::from(b) + 1;
        }
        if matches!(
            b,
            b'a' | b'e' | b'i' | b'o' | b'u' | b'A' | b'E' | b'I' | b'O' | b'U'
        ) {
            vowels += u64::from(b) + 1;
        }
    }
    format!("{spaces} {vowels}\n")
}

fn jump_table_expected() -> String {
    let mut acc: u64 = 1;
    for b in 0u8..=255 {
        let next = match b {
            10 => acc + 3,
            11 => acc * 2 + 1,
            13 => acc + u64::from(b),
            15 => acc * 3 + 7,
            16 => acc + 19,
            18 => acc * 5 + 2,
            _ => acc + 1,
        };
        acc = next % 1_000_000_007;
    }
    format!("{acc}\n")
}

fn constant_byte_matches_lower_to_static_lookup_tables() {
    for (name, source, expected) in [
        ("color", COLOR_PROGRAM, color_expected()),
        ("ascii", ASCII_CLASS_PROGRAM, ascii_expected()),
    ] {
        let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let passed = scalar::passes(&lowered);
        assert_eq!(scalar::check(&passed), Ok(()), "{name} malformed");
        assert!(
            has_static_table_load(&passed),
            "{name} should load from a static lookup table"
        );
        assert!(
            max_switch_arms(&passed) <= 2,
            "{name} should have no multi-way switch after lookup lowering, got {}",
            max_switch_arms(&passed)
        );

        let before = scalar::run(&lowered);
        let after = scalar::run(&passed);
        assert_eq!(before.status, 0);
        assert_eq!(after, before);
        assert_eq!(String::from_utf8(after.stdout).unwrap(), expected, "{name}");

        let mut saw_x86 = false;
        let mut saw_arm64 = false;
        for target in Target::ALL {
            let bytes = compile(source.as_bytes(), *target).unwrap();
            if aarch64::is_executable(&bytes) {
                let ran = aarch64::run(&bytes);
                assert_eq!(ran.status, 0, "{name} arm64");
                assert_eq!(
                    String::from_utf8(ran.stdout).unwrap(),
                    expected,
                    "{name} arm64"
                );
            }
            if let Some((machine, insns)) = machine_code::instructions(&bytes) {
                let indirect = insns.iter().filter(|i| i.kind == Kind::Indirect).count();
                assert_eq!(
                    indirect, 0,
                    "{name} on {machine:?} should not use a jump table"
                );
                match machine {
                    Machine::X86_64 => saw_x86 = true,
                    Machine::Arm64 => saw_arm64 = true,
                }
            }
        }
        assert!(saw_x86 && saw_arm64, "checked both x86-64 and arm64 ELF");
    }

    // Specifically check that `color(b: Byte) -> Option[0..6]` itself compiles
    // with no jump table and adds no linear branch chain compared to a baseline
    // without the 6-arm match (excluding _start CPU-feature prologue branches).
    let quiet_color = "\
fn color(b: Byte) -> Option[0..6] {
  match b {
    'r' { 0 }
    'o' { 1 }
    'y' { 2 }
    'g' { 3 }
    'b' { 4 }
    'v' { 5 }
    _ { .none }
  }
}

fn main() {
  mut acc: 0..1_000_000 = 0
  loop i in 0..256 {
    b: Byte = i
    v: 0..7 = match color(b) {
      .some(n) { n + 1 }
      .none { 0 }
    }
    acc = (acc + v) % 1_000_000
  }
  _ = acc
}
";
    let quiet_baseline = "\
fn color(b: Byte) -> Option[0..6] {
  if b == 'r' { 0 } else { .none }
}

fn main() {
  mut acc: 0..1_000_000 = 0
  loop i in 0..256 {
    b: Byte = i
    v: 0..7 = match color(b) {
      .some(n) { n + 1 }
      .none { 0 }
    }
    acc = (acc + v) % 1_000_000
  }
  _ = acc
}
";
    for target in Target::ALL {
        let bytes = compile(quiet_color.as_bytes(), *target).unwrap();
        let base_bytes = compile(quiet_baseline.as_bytes(), *target).unwrap();
        let (Some((machine, insns)), Some((_, base_insns))) = (
            machine_code::instructions(&bytes),
            machine_code::instructions(&base_bytes),
        ) else {
            continue;
        };
        let indirect = insns.iter().filter(|i| i.kind == Kind::Indirect).count();
        let branches = insns
            .iter()
            .filter(|i| matches!(i.kind, Kind::Branch(_)))
            .count();
        let base_branches = base_insns
            .iter()
            .filter(|i| matches!(i.kind, Kind::Branch(_)))
            .count();
        assert_eq!(
            indirect, 0,
            "color on {machine:?} should not emit indirect jump"
        );
        assert!(
            branches <= base_branches + 1,
            "color on {machine:?} emitted {branches} branches vs {base_branches} for 1-arm baseline; expected bounds check + static table load"
        );
    }
}

fn dense_non_constant_match_lowers_to_jump_table() {
    let lowered = lower(DENSE_JUMP_TABLE_PROGRAM.as_bytes()).unwrap();
    let passed = scalar::passes(&lowered);
    assert_eq!(scalar::check(&passed), Ok(()));
    assert!(
        max_switch_arms(&passed) >= 6,
        "dense non-constant match should keep a multi-way Switch, got {}",
        max_switch_arms(&passed)
    );

    let expected = jump_table_expected();
    let after = scalar::run(&passed);
    assert_eq!(after.status, 0);
    assert_eq!(String::from_utf8(after.stdout).unwrap(), expected);

    let mut saw_x86 = false;
    let mut saw_arm64 = false;
    for target in Target::ALL {
        let bytes = compile(DENSE_JUMP_TABLE_PROGRAM.as_bytes(), *target).unwrap();
        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, 0);
            assert_eq!(String::from_utf8(ran.stdout).unwrap(), expected);
        }
        if let Some((machine, insns)) = machine_code::instructions(&bytes) {
            let indirect = insns.iter().filter(|i| i.kind == Kind::Indirect).count();
            assert!(
                indirect >= 1,
                "dense non-constant match on {machine:?} should emit a jump table"
            );
            match machine {
                Machine::X86_64 => saw_x86 = true,
                Machine::Arm64 => saw_arm64 = true,
            }
        }
    }
    assert!(saw_x86 && saw_arm64, "checked both x86-64 and arm64 ELF");
}

fn constant_and_jump_table_byte_matches_run_identically_for_all_256_bytes() {
    let targets = runnable();
    let has_node = crate::webassembly::node();
    for (name, source, expected) in [
        ("color", COLOR_PROGRAM, color_expected()),
        ("ascii", ASCII_CLASS_PROGRAM, ascii_expected()),
        ("jump_table", DENSE_JUMP_TABLE_PROGRAM, jump_table_expected()),
    ] {
        let program = scalar::passes(&lower(source.as_bytes()).unwrap());
        let said = scalar::run(&program);
        assert_eq!(String::from_utf8(said.stdout.clone()).unwrap(), expected, "{name}");
        for &target in &targets {
            scalar_runs_as(&program, target, &said);
        }
        if has_node {
            crate::webassembly::agree(&program);
        }
    }
}

#[derive(Clone, Copy, Debug)]
enum Shape {
    ConstInt,
    ConstOption,
    ConstText,
    NonConst,
}

#[derive(Debug)]
struct Case {
    ty: Int,
    shape: Shape,
    literals: Vec<i128>,
    subjects: Vec<i128>,
}

fn gen_case(g: &mut Gen) -> Case {
    let ty = *g.pick(INTS);
    let shape = *g.pick(&[
        Shape::ConstInt,
        Shape::ConstOption,
        Shape::ConstText,
        Shape::NonConst,
    ]);
    let mut literals: Vec<i128> = Vec::new();
    let dense = g.one_in(2);
    if dense {
        let start = value(g, ty);
        let count = 4 + g.below(12) as i128;
        let direction = if start > ty.max() - 60 { -1 } else { 1 };
        let mut cur = start;
        for _ in 0..count {
            let step = 1 + g.below(5) as i128;
            if (ty.min()..=ty.max()).contains(&cur) && !literals.contains(&cur) {
                literals.push(cur);
            }
            cur = cur.saturating_add(direction * step);
        }
    } else {
        for _ in 0..2 + g.below(10) {
            let n = value(g, ty);
            if !literals.contains(&n) {
                literals.push(n);
            }
        }
    }
    if literals.is_empty() {
        literals.push(ty.min());
    }
    let min_lit = *literals.iter().min().unwrap();
    let max_lit = *literals.iter().max().unwrap();
    let mut subjects = vec![
        ty.min(),
        ty.max(),
        min_lit.saturating_sub(1).clamp(ty.min(), ty.max()),
        min_lit,
        max_lit,
        max_lit.saturating_add(1).clamp(ty.min(), ty.max()),
    ];
    for _ in 0..6 {
        let base = literals[g.below(literals.len())];
        let delta = g.below(3) as i128 - 1;
        subjects.push(base.saturating_add(delta).clamp(ty.min(), ty.max()));
    }
    for _ in 0..3 {
        subjects.push(value(g, ty));
    }
    Case {
        ty,
        shape,
        literals,
        subjects,
    }
}

fn render_case(case: &Case) -> (String, Vec<String>) {
    let mut source = String::new();
    match case.shape {
        Shape::ConstInt => {
            source.push_str(&format!("fn f(x: {}) -> Int {{\n  match x {{\n", case.ty.name));
            for (i, lit) in case.literals.iter().enumerate() {
                let val = (i as i64) * 3 - 5;
                source.push_str(&format!("    {lit} {{ {val} }}\n"));
            }
            source.push_str("    _ { -999 }\n  }\n}\n");
        }
        Shape::ConstOption => {
            source.push_str(&format!(
                "fn f(x: {}) -> Option[0..32] {{\n  match x {{\n",
                case.ty.name
            ));
            for (i, lit) in case.literals.iter().enumerate() {
                let val = i % 32;
                source.push_str(&format!("    {lit} {{ {val} }}\n"));
            }
            source.push_str("    _ { .none }\n  }\n}\n");
        }
        Shape::ConstText => {
            source.push_str(&format!("fn f(x: {}) -> str {{\n  match x {{\n", case.ty.name));
            for (i, lit) in case.literals.iter().enumerate() {
                source.push_str(&format!("    {lit} {{ \"arm_{i}\" }}\n"));
            }
            source.push_str("    _ { \"miss\" }\n  }\n}\n");
        }
        Shape::NonConst => {
            source.push_str(&format!(
                "fn f(x: {}, k: 0..1000) -> Int {{\n  match x {{\n",
                case.ty.name
            ));
            for (i, lit) in case.literals.iter().enumerate() {
                let add = (i as i64) + 1;
                source.push_str(&format!("    {lit} {{ k * 2 + {add} }}\n"));
            }
            source.push_str("    _ { k - 7 }\n  }\n}\n");
        }
    }

    source.push_str("\nfn main() <Console, Alloc> {\n");
    let mut expected = Vec::with_capacity(case.subjects.len());
    for (idx, &s) in case.subjects.iter().enumerate() {
        let pos = case.literals.iter().position(|&l| l == s);
        match case.shape {
            Shape::ConstInt => {
                source.push_str(&format!(
                    "  x{idx}: {} = {s}\n  print(\"{{f(x{idx})}}\")\n",
                    case.ty.name
                ));
                let out = pos.map_or(-999i64, |i| (i as i64) * 3 - 5);
                expected.push(out.to_string());
            }
            Shape::ConstOption => {
                source.push_str(&format!(
                    "  x{idx}: {} = {s}\n  match f(x{idx}) {{\n    .some(v) {{ print(\"{{v}}\") }}\n    .none {{ print(\"none\") }}\n  }}\n",
                    case.ty.name
                ));
                expected.push(pos.map_or_else(|| "none".to_string(), |i| (i % 32).to_string()));
            }
            Shape::ConstText => {
                source.push_str(&format!(
                    "  x{idx}: {} = {s}\n  print(f(x{idx}))\n",
                    case.ty.name
                ));
                expected.push(pos.map_or_else(|| "miss".to_string(), |i| format!("arm_{i}")));
            }
            Shape::NonConst => {
                let k = (idx as i64) + 10;
                source.push_str(&format!(
                    "  x{idx}: {} = {s}\n  print(\"{{f(x{idx}, {k})}}\")\n",
                    case.ty.name
                ));
                let out = pos.map_or(k - 7, |i| k * 2 + (i as i64) + 1);
                expected.push(out.to_string());
            }
        }
    }
    source.push_str("}\n");
    (with_header(source), expected)
}

fn generated_integer_matches_agree_with_sequential_model_on_evaluator_and_arm64() {
    generate::check(41, 20, gen_case, |case: &Case| {
        let (source, expected) = render_case(case);
        let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}"));
        let passed = scalar::passes(&lowered);
        assert_eq!(scalar::check(&passed), Ok(()), "malformed for {source}");
        let before = scalar::run(&lowered);
        let after = scalar::run(&passed);
        assert_eq!(before.status, 0, "for {source}");
        assert_eq!(after, before, "passes changed result for {source}");
        let printed = String::from_utf8(after.stdout.clone()).unwrap();
        let lines: Vec<&str> = printed.lines().collect();
        assert_eq!(lines, expected, "for {case:?}");
        for bytes in arm64_executables(&passed) {
            let ran = aarch64::run(&bytes);
            assert_eq!(
                (ran.stdout, ran.status),
                (after.stdout.clone(), after.status),
                "arm64 mismatch for {case:?}"
            );
        }
    });
}

fn generated_integer_matches_agree_with_sequential_model_on_runnable_targets() {
    let targets = runnable();
    let has_node = crate::webassembly::node();
    generate::check(42, 12, gen_case, |case: &Case| {
        let (source, expected) = render_case(case);
        let passed = scalar::passes(
            &lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for {source}")),
        );
        let said = scalar::run(&passed);
        let printed = String::from_utf8(said.stdout.clone()).unwrap();
        let lines: Vec<&str> = printed.lines().collect();
        assert_eq!(lines, expected, "for {case:?}");
        for &target in &targets {
            scalar_runs_as(&passed, target, &said);
        }
        if has_node {
            crate::webassembly::agree(&passed);
        }
    });
}

/// Regression test for stale `consts` tracking in `scalar::lookup`: when an
/// earlier block `b1` lowers a same-constant switch by emitting a fresh
/// `Op::Constant`, a later block `b2 > b1` whose switch targets `b1` must not
/// reuse `b1`'s newly emitted constant SSA value across non-dominating blocks.
fn chained_constant_switches_preserve_ssa_dominance() {
    use smith::scalar::{Bits, Block, Function, Instruction, Jump, Place, Program, System, Type, Value};

    // Helper function:
    //   block 0 (x: u8, y: u8) -> jump block 2
    //   block 1: switch x [3, 3, 3, 3]
    //   block 2: switch y [1, 1, 1, 1]
    //   block 3: %c = const 42 : u8; return %c
    let helper = Function {
        types: vec![Type::Int(Bits::B8), Type::Int(Bits::B8), Type::Int(Bits::B8)],
        results: vec![Type::Int(Bits::B8)],
        blocks: vec![
            Block {
                params: vec![Value(0), Value(1)],
                instructions: vec![],
                end: End::Jump(Jump {
                    block: 2,
                    args: vec![],
                }),
            },
            Block {
                params: vec![],
                instructions: vec![],
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump { block: 3, args: vec![] },
                        Jump { block: 3, args: vec![] },
                        Jump { block: 3, args: vec![] },
                        Jump { block: 3, args: vec![] },
                    ],
                },
            },
            Block {
                params: vec![],
                instructions: vec![],
                end: End::Switch {
                    on: Value(1),
                    jumps: vec![
                        Jump { block: 1, args: vec![] },
                        Jump { block: 1, args: vec![] },
                        Jump { block: 1, args: vec![] },
                        Jump { block: 1, args: vec![] },
                    ],
                },
            },
            Block {
                params: vec![],
                instructions: vec![Instruction {
                    results: vec![Value(2)],
                    op: Op::Constant(Constant::Int(42)),
                    at: Place::NONE,
                }],
                end: End::Return(vec![Value(2)]),
            },
        ],
        cold: false,
        name: "chained".to_string(),
    };

    let main = Function {
        types: vec![Type::Int(Bits::B8), Type::Int(Bits::B8), Type::Int(Bits::B8)],
        results: vec![],
        blocks: vec![Block {
            params: vec![],
            instructions: vec![
                Instruction {
                    results: vec![Value(0)],
                    op: Op::Constant(Constant::Int(0)),
                    at: Place::NONE,
                },
                Instruction {
                    results: vec![Value(1)],
                    op: Op::Constant(Constant::Int(0)),
                    at: Place::NONE,
                },
                Instruction {
                    results: vec![Value(2)],
                    op: Op::Call {
                        function: 0,
                        args: vec![Value(0), Value(1)],
                    },
                    at: Place::NONE,
                },
                Instruction {
                    results: vec![],
                    op: Op::System {
                        call: System::Exit,
                        args: vec![Value(2)],
                    },
                    at: Place::NONE,
                },
            ],
            end: End::Return(vec![]),
        }],
        cold: false,
        name: "main".to_string(),
    };

    let program = Program {
        data: vec![],
        functions: vec![helper, main],
        main: 1,
    };
    assert_eq!(scalar::check(&program), Ok(()));
    assert_eq!(scalar::run(&program).status, 42);

    let removed = scalar::remove(program.clone());
    assert_eq!(scalar::check(&removed), Ok(()));
    assert_eq!(scalar::run(&removed).status, 42);

    let passed = scalar::passes(&program);
    assert_eq!(scalar::check(&passed), Ok(()));
    assert_eq!(scalar::run(&passed).status, 42);

    // Non-collapsible variant where block 1 (`switch x [3, 4, 3, 4]`) and
    // block 2 (`switch y [1, 3, 4, 1]`) both survive `collapse` and reach
    // `lookup::transform` in the same pass.
    let chained = Function {
        types: vec![
            Type::Int(Bits::B8),
            Type::Int(Bits::B8),
            Type::Int(Bits::B8),
            Type::Int(Bits::B8),
        ],
        results: vec![Type::Int(Bits::B8)],
        blocks: vec![
            Block {
                params: vec![Value(0), Value(1)],
                instructions: vec![],
                end: End::Jump(Jump {
                    block: 2,
                    args: vec![],
                }),
            },
            Block {
                params: vec![],
                instructions: vec![],
                end: End::Switch {
                    on: Value(0),
                    jumps: vec![
                        Jump { block: 3, args: vec![] },
                        Jump { block: 4, args: vec![] },
                        Jump { block: 3, args: vec![] },
                        Jump { block: 4, args: vec![] },
                    ],
                },
            },
            Block {
                params: vec![],
                instructions: vec![],
                end: End::Switch {
                    on: Value(1),
                    jumps: vec![
                        Jump { block: 1, args: vec![] },
                        Jump { block: 3, args: vec![] },
                        Jump { block: 4, args: vec![] },
                        Jump { block: 1, args: vec![] },
                    ],
                },
            },
            Block {
                params: vec![],
                instructions: vec![Instruction {
                    results: vec![Value(2)],
                    op: Op::Constant(Constant::Int(42)),
                    at: Place::NONE,
                }],
                end: End::Return(vec![Value(2)]),
            },
            Block {
                params: vec![],
                instructions: vec![Instruction {
                    results: vec![Value(3)],
                    op: Op::Constant(Constant::Int(42)),
                    at: Place::NONE,
                }],
                end: End::Return(vec![Value(3)]),
            },
        ],
        cold: false,
        name: "chained_distinct".to_string(),
    };
    let program2 = Program {
        data: vec![],
        functions: vec![chained, program.functions[1].clone()],
        main: 1,
    };
    assert_eq!(scalar::check(&program2), Ok(()));
    let removed2 = scalar::remove(program2.clone());
    assert_eq!(scalar::check(&removed2), Ok(()));
    assert_eq!(max_switch_arms(&removed2), 0);
    assert_eq!(scalar::run(&removed2).status, 42);
}
