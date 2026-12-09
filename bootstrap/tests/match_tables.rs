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
    (
        "sentinel_option_lookup_table_uses_single_byte_load",
        sentinel_option_lookup_table_uses_single_byte_load,
    ),
    (
        "sentinel_option_ranges_and_256_value_fallback",
        sentinel_option_ranges_and_256_value_fallback,
    ),
    (
        "negative_constant_arms_lower_to_static_lookup_table",
        negative_constant_arms_lower_to_static_lookup_table,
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
    (
        "sentinel_option_runs_identically_on_runnable_targets",
        sentinel_option_runs_identically_on_runnable_targets,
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

const COLOR_TRY_PROGRAM: &str = "\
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

fn score_try(b: Byte, k: 0..1000) -> Option[0..1006] {
  c = try color(b)
  c + k
}

fn main() <Console, Alloc> {
  mut acc: 0..1_000_000_007 = 0
  loop i in 0..256 {
    b: Byte = i
    k: 0..1000 = i
    v: 0..1007 = match score_try(b, k) {
      .some(n) { n + 1 }
      .none { 0 }
    }
    acc = (acc + v) % 1_000_000_007
  }
  print(\"{acc}\")
}
";

const TUPLE_PAIR_PROGRAM: &str = "\
use std.console (Console, print)

fn pair(b: Byte) -> (Byte, Byte) {
  match b {
    'r' { (0, 0) }
    'o' { (0, 1) }
    'y' { (0, 2) }
    'g' { (0, 3) }
    'b' { (0, 4) }
    'v' { (0, 5) }
    _ { (1, 0) }
  }
}

fn main() <Console, Alloc> {
  mut acc: 0..1_000_000_007 = 0
  loop i in 0..256 {
    b: Byte = i
    (t, v) = pair(b)
    acc = (acc * 31 + t * 257 + v) % 1_000_000_007
  }
  print(\"{acc}\")
}
";

fn color_try_expected() -> String {
    let mut acc: u64 = 0;
    for i in 0u64..256 {
        let b = i as u8;
        let c: Option<u64> = match b {
            b'r' => Some(0),
            b'o' => Some(1),
            b'y' => Some(2),
            b'g' => Some(3),
            b'b' => Some(4),
            b'v' => Some(5),
            _ => None,
        };
        let v = c.map_or(0, |n| n + i + 1);
        acc = (acc + v) % 1_000_000_007;
    }
    format!("{acc}\n")
}

fn tuple_pair_expected() -> String {
    let mut acc: u64 = 0;
    for i in 0u64..256 {
        let (t, v): (u64, u64) = match i as u8 {
            b'r' => (0, 0),
            b'o' => (0, 1),
            b'y' => (0, 2),
            b'g' => (0, 3),
            b'b' => (0, 4),
            b'v' => (0, 5),
            _ => (1, 0),
        };
        acc = (acc * 31 + t * 257 + v) % 1_000_000_007;
    }
    format!("{acc}\n")
}

/// Checks whether any instruction in an x86-64 ELF instruction stream is a
/// 64-bit `shl reg, 1` (`48/49 c1 e0..e7 01` or `48/49 d1 e0..e7`).
fn has_x86_shl_by_1(elf: &[u8], insns: &[machine_code::Instruction]) -> bool {
    insns.iter().any(|i| {
        let bytes = &elf[i.at..i.at + i.len];
        (bytes.len() == 4
            && matches!(bytes[0], 0x48 | 0x49)
            && bytes[1] == 0xc1
            && (0xe0..=0xe7).contains(&bytes[2])
            && bytes[3] == 0x01)
            || (bytes.len() == 3
                && matches!(bytes[0], 0x48 | 0x49)
                && bytes[1] == 0xd1
                && (0xe0..=0xe7).contains(&bytes[2]))
    })
}

/// Checks whether any instruction in an arm64 ELF instruction stream is a
/// 64-bit `lsl xd, xn, #1` (`ubfm xd, xn, #63, #62`).
fn has_arm64_lsl_by_1(elf: &[u8], insns: &[machine_code::Instruction]) -> bool {
    insns.iter().any(|i| {
        i.len == 4 && {
            let word = u32::from_le_bytes(elf[i.at..i.at + 4].try_into().unwrap());
            (word & 0xffff_fc00) == 0xd37f_f800
        }
    })
}

fn sentinel_option_lookup_table_uses_single_byte_load() {
    use smith::scalar::{Binary, Bits, Type};

    let lowered = lower(COLOR_TRY_PROGRAM.as_bytes()).unwrap();
    let passed = scalar::passes(&lowered);
    assert_eq!(scalar::check(&passed), Ok(()));

    // The `'b'..='y'` span plus wildcard is 25 entries; with a 1-byte sentinel
    // table it occupies 25 bytes (not 50), with `0xff` for `.none` and `0..=5`
    // for `'r','o','y','g','b','v'`.
    let (table_id, table) = passed
        .data
        .iter()
        .enumerate()
        .find(|(_, d)| d.bytes.len() == 25 && d.addresses.is_empty())
        .unwrap_or_else(|| {
            panic!(
                "expected 25-byte 1-byte-per-entry sentinel table, got data lengths {:?}",
                passed.data.iter().map(|d| d.bytes.len()).collect::<Vec<_>>()
            )
        });
    assert!(
        !passed.data.iter().any(|d| d.bytes.len() == 50),
        "should not emit a 50-byte 2-byte-per-entry table"
    );
    assert_eq!(table.bytes[(b'r' - b'b') as usize], 0);
    assert_eq!(table.bytes[(b'o' - b'b') as usize], 1);
    assert_eq!(table.bytes[(b'y' - b'b') as usize], 2);
    assert_eq!(table.bytes[(b'g' - b'b') as usize], 3);
    assert_eq!(table.bytes[0], 4);
    assert_eq!(table.bytes[(b'v' - b'b') as usize], 5);
    assert_eq!(table.bytes[24], 0xff);

    // Every function referencing the lookup table performs a single B8 load
    // from the table address and no `ShiftLeft` scaling by 2.
    let mut table_b8_loads = 0usize;
    let mut shl_ops = 0usize;
    for f in &passed.functions {
        let mut table_ptrs = vec![false; f.types.len()];
        for block in &f.blocks {
            for ins in &block.instructions {
                if let (Op::Constant(Constant::Data(id)), [r]) = (&ins.op, &ins.results[..])
                    && *id == table_id
                {
                    table_ptrs[r.0] = true;
                }
            }
        }
        if !table_ptrs.iter().any(|&p| p) {
            continue;
        }
        let mut grew = true;
        while grew {
            grew = false;
            for block in &f.blocks {
                for ins in &block.instructions {
                    if let (
                        Op::Binary {
                            op: Binary::Add,
                            a,
                            b,
                         .. },
                        [r],
                    ) = (&ins.op, &ins.results[..])
                        && (table_ptrs[a.0] || table_ptrs[b.0])
                        && !table_ptrs[r.0]
                    {
                        table_ptrs[r.0] = true;
                        grew = true;
                    }
                }
            }
        }
        for block in &f.blocks {
            for ins in &block.instructions {
                if let Op::Load {
                    ty: Type::Int(Bits::B8),
                    address,
                } = ins.op
                    && table_ptrs[address.0]
                {
                    table_b8_loads += 1;
                }
                if matches!(ins.op, Op::Binary { op: Binary::ShiftLeft, .. }) {
                    shl_ops += 1;
                }
            }
        }
    }
    assert_eq!(
        table_b8_loads, 1,
        "expected a single 1-byte table load, got {table_b8_loads}"
    );
    assert_eq!(
        shl_ops, 0,
        "expected no ShiftLeft for 1-byte table, got {shl_ops}"
    );

    let expected = color_try_expected();
    let ran_eval = scalar::run(&passed);
    assert_eq!(ran_eval.status, 0);
    assert_eq!(String::from_utf8(ran_eval.stdout).unwrap(), expected);

    // Check x86-64 and arm64 ELF machine code: no indirect jumps and
    // no `shl reg, 1` / `lsl xd, xn, #1`.
    let mut saw_x86 = false;
    let mut saw_arm64 = false;
    for target in Target::ALL {
        let bytes = compile(COLOR_TRY_PROGRAM.as_bytes(), *target).unwrap();
        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, 0);
            assert_eq!(String::from_utf8(ran.stdout).unwrap(), expected);
        }
        if let Some((machine, insns)) = machine_code::instructions(&bytes) {
            let indirect = insns.iter().filter(|i| i.kind == Kind::Indirect).count();
            assert_eq!(indirect, 0, "color_try on {machine:?} should not use a jump table");
            match machine {
                Machine::X86_64 => {
                    assert!(
                        !has_x86_shl_by_1(&bytes, &insns),
                        "color_try on x86-64 should not emit `shl reg, 1`"
                    );
                    saw_x86 = true;
                }
                Machine::Arm64 => {
                    assert!(
                        !has_arm64_lsl_by_1(&bytes, &insns),
                        "color_try on arm64 should not emit `lsl xd, xn, #1`"
                    );
                    saw_arm64 = true;
                }
            }
        }
    }
    assert!(saw_x86 && saw_arm64, "checked both x86-64 and arm64 ELF");
}

fn build_option_range_program(range_ty: &str, arms: &[(i64, i64)], loop_hi: u64) -> String {
    let mut s = String::from("use std.console (Console, print)\n\n");
    s.push_str(&format!("fn lookup_opt(b: Byte) -> Option[{range_ty}] {{\n  match b {{\n"));
    for &(k, v) in arms {
        s.push_str(&format!("    {k} {{ {v} }}\n"));
    }
    s.push_str("    _ { .none }\n  }\n}\n\n");
    s.push_str(&format!(
        "fn main() <Console, Alloc> {{\n  mut acc: Int = 0\n  loop i in 0..{loop_hi} {{\n    b: Byte = i\n    v: Int = match lookup_opt(b) {{\n      .some(n) {{ n + i + 1000 }}\n      .none {{ -7 }}\n    }}\n    acc = (acc * 13 + v) % 1_000_000_007\n  }}\n  print(\"{{acc}}\")\n}}\n"
    ));
    s
}

fn option_range_expected(arms: &[(i64, i64)], loop_hi: u64) -> String {
    let mut acc: i64 = 0;
    for i in 0..loop_hi {
        let found = arms.iter().find(|&&(k, _)| k == i as i64).map(|&(_, v)| v);
        let v = found.map_or(-7, |n| n + i as i64 + 1000);
        acc = (acc * 13 + v) % 1_000_000_007;
    }
    format!("{acc}\n")
}

/// Builds a `scalar::Program` with an `(n_some + 1)`-entry `Switch` whose
/// `.some` arms use `0..n_some` plus a `.none` default.
/// - `n_some = 255`: 255 `.some` values (`0..=254`) -> sentinel `255` (1-byte table, 256 bytes).
/// - `n_some = 256`: all 256 byte values (`0..=255`) -> 2-byte fallback table (514 bytes).
///
/// `two_dest` selects `lower_two` vs `lower_single`.
fn build_full_n_scalar_program(n_some: u64, two_dest: bool) -> scalar::Program {
    use smith::scalar::{Binary, Bits, Block, Function, Instruction, Jump, Place, Program, System, Type, Value};

    let n_total = n_some + 1;
    let mut types = vec![Type::Int(Bits::B16)]; // Value(0) = x
    let mut blocks = Vec::new();
    let mut switch_jumps = Vec::with_capacity(n_total as usize);

    blocks.push(Block {
        params: vec![Value(0)],
        instructions: vec![],
        end: End::Return(vec![]),
    });

    if !two_dest {
        for i in 0..n_some {
            let t = Value(types.len());
            types.push(Type::Int(Bits::B8));
            let v = Value(types.len());
            types.push(Type::Int(Bits::B8));
            let b_idx = blocks.len();
            blocks.push(Block {
                params: vec![],
                instructions: vec![
                    Instruction {
                        results: vec![t],
                        op: Op::Constant(Constant::Int(0)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![v],
                        op: Op::Constant(Constant::Int(i)),
                        at: Place::NONE,
                    },
                ],
                end: End::Return(vec![t, v]),
            });
            switch_jumps.push(Jump {
                block: b_idx,
                args: vec![],
            });
        }
        let t = Value(types.len());
        types.push(Type::Int(Bits::B8));
        let v = Value(types.len());
        types.push(Type::Int(Bits::B8));
        let none_idx = blocks.len();
        blocks.push(Block {
            params: vec![],
            instructions: vec![
                Instruction {
                    results: vec![t],
                    op: Op::Constant(Constant::Int(1)),
                    at: Place::NONE,
                },
                Instruction {
                    results: vec![v],
                    op: Op::Constant(Constant::Int(0)),
                    at: Place::NONE,
                },
            ],
            end: End::Return(vec![t, v]),
        });
        switch_jumps.push(Jump {
            block: none_idx,
            args: vec![],
        });
    } else {
        let some_val = Value(types.len());
        types.push(Type::Int(Bits::B8));
        let zero_t = Value(types.len());
        types.push(Type::Int(Bits::B8));
        blocks.push(Block {
            params: vec![some_val],
            instructions: vec![Instruction {
                results: vec![zero_t],
                op: Op::Constant(Constant::Int(0)),
                at: Place::NONE,
            }],
            end: End::Return(vec![zero_t, some_val]),
        });
        let one_t = Value(types.len());
        types.push(Type::Int(Bits::B8));
        let zero_v = Value(types.len());
        types.push(Type::Int(Bits::B8));
        blocks.push(Block {
            params: vec![],
            instructions: vec![
                Instruction {
                    results: vec![one_t],
                    op: Op::Constant(Constant::Int(1)),
                    at: Place::NONE,
                },
                Instruction {
                    results: vec![zero_v],
                    op: Op::Constant(Constant::Int(0)),
                    at: Place::NONE,
                },
            ],
            end: End::Return(vec![one_t, zero_v]),
        });
        for i in 0..n_some {
            let v = Value(types.len());
            types.push(Type::Int(Bits::B8));
            let b_idx = blocks.len();
            blocks.push(Block {
                params: vec![],
                instructions: vec![Instruction {
                    results: vec![v],
                    op: Op::Constant(Constant::Int(i)),
                    at: Place::NONE,
                }],
                end: End::Jump(Jump {
                    block: 1,
                    args: vec![v],
                }),
            });
            switch_jumps.push(Jump {
                block: b_idx,
                args: vec![],
            });
        }
        switch_jumps.push(Jump {
            block: 2,
            args: vec![],
        });
    }

    blocks[0].end = End::Switch {
        on: Value(0),
        jumps: switch_jumps,
    };

    let helper = Function {
        types,
        results: vec![Type::Int(Bits::B8), Type::Int(Bits::B8)],
        blocks,
        cold: false,
        name: format!("full_{n_some}"),
    };

    let mut m_types = Vec::new();
    let mut new_val = |ty: Type| -> Value {
        let v = Value(m_types.len());
        m_types.push(ty);
        v
    };
    let c0_16 = new_val(Type::Int(Bits::B16));
    let i_param = new_val(Type::Int(Bits::B16));
    let c_total = new_val(Type::Int(Bits::B16));
    let done = new_val(Type::Int(Bits::B8));
    let tag = new_val(Type::Int(Bits::B8));
    let val = new_val(Type::Int(Bits::B8));
    let c_none = new_val(Type::Int(Bits::B16));
    let is_none_idx = new_val(Type::Int(Bits::B8));
    let i_narrow = new_val(Type::Int(Bits::B8));
    let c0_8 = new_val(Type::Int(Bits::B8));
    let exp_val = new_val(Type::Int(Bits::B8));
    let tag_ok = new_val(Type::Int(Bits::B8));
    let val_ok = new_val(Type::Int(Bits::B8));
    let both_ok = new_val(Type::Int(Bits::B8));
    let c1_16 = new_val(Type::Int(Bits::B16));
    let next_i = new_val(Type::Int(Bits::B16));
    let exit_ok = new_val(Type::Int(Bits::B8));
    let exit_fail = new_val(Type::Int(Bits::B8));

    let main = Function {
        types: m_types,
        results: vec![],
        blocks: vec![
            Block {
                params: vec![],
                instructions: vec![Instruction {
                    results: vec![c0_16],
                    op: Op::Constant(Constant::Int(0)),
                    at: Place::NONE,
                }],
                end: End::Jump(Jump {
                    block: 1,
                    args: vec![c0_16],
                }),
            },
            Block {
                params: vec![i_param],
                instructions: vec![
                    Instruction {
                        results: vec![c_total],
                        op: Op::Constant(Constant::Int(n_total)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![done],
                        op: Op::Compare {
                            op: smith::scalar::Compare::Equal,
                            a: i_param,
                            b: c_total,
                         secret: false },
                        at: Place::NONE,
                    },
                ],
                end: End::Switch {
                    on: done,
                    jumps: vec![
                        Jump {
                            block: 2,
                            args: vec![],
                        },
                        Jump {
                            block: 3,
                            args: vec![],
                        },
                    ],
                },
            },
            Block {
                params: vec![],
                instructions: vec![
                    Instruction {
                        results: vec![tag, val],
                        op: Op::Call {
                            function: 0,
                            args: vec![i_param],
                        },
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![c_none],
                        op: Op::Constant(Constant::Int(n_some)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![is_none_idx],
                        op: Op::Compare {
                            op: smith::scalar::Compare::Equal,
                            a: i_param,
                            b: c_none,
                         secret: false },
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![i_narrow],
                        op: Op::Narrow(i_param),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![c0_8],
                        op: Op::Constant(Constant::Int(0)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![exp_val],
                        op: Op::Choose {
                            on: is_none_idx,
                            then: c0_8,
                            otherwise: i_narrow,
                         secret: false },
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![tag_ok],
                        op: Op::Compare {
                            op: smith::scalar::Compare::Equal,
                            a: tag,
                            b: is_none_idx,
                         secret: false },
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![val_ok],
                        op: Op::Compare {
                            op: smith::scalar::Compare::Equal,
                            a: val,
                            b: exp_val,
                         secret: false },
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![both_ok],
                        op: Op::Binary {
                            op: Binary::And,
                            a: tag_ok,
                            b: val_ok,
                         secret: false },
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![c1_16],
                        op: Op::Constant(Constant::Int(1)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![next_i],
                        op: Op::Binary {
                            op: Binary::Add,
                            a: i_param,
                            b: c1_16,
                         secret: false },
                        at: Place::NONE,
                    },
                ],
                end: End::Switch {
                    on: both_ok,
                    jumps: vec![
                        Jump {
                            block: 4,
                            args: vec![],
                        },
                        Jump {
                            block: 1,
                            args: vec![next_i],
                        },
                    ],
                },
            },
            Block {
                params: vec![],
                instructions: vec![
                    Instruction {
                        results: vec![exit_ok],
                        op: Op::Constant(Constant::Int(0)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![],
                        op: Op::System {
                            call: System::Exit,
                            args: vec![exit_ok],
                        },
                        at: Place::NONE,
                    },
                ],
                end: End::Return(vec![]),
            },
            Block {
                params: vec![],
                instructions: vec![
                    Instruction {
                        results: vec![exit_fail],
                        op: Op::Constant(Constant::Int(1)),
                        at: Place::NONE,
                    },
                    Instruction {
                        results: vec![],
                        op: Op::System {
                            call: System::Exit,
                            args: vec![exit_fail],
                        },
                        at: Place::NONE,
                    },
                ],
                end: End::Return(vec![]),
            },
        ],
        cold: false,
        name: "main".to_string(),
    };

    Program {
        data: vec![],
        functions: vec![helper, main],
        main: 1,
    }
}

fn sentinel_option_ranges_and_256_value_fallback() {
    // Compact Smith boundary matches covering Option[0..254], Option[0..255],
    // Option[1..256] (255 used -> sentinel 0), Option[-10..10] (-1 = 0xff used),
    // and (Byte, Byte) tuple soundness.
    let arms_254 = [(10, 0), (11, 42), (12, 127), (13, 252), (14, 253)];
    let arms_255 = [(10, 0), (11, 1), (12, 128), (13, 253), (14, 254)];
    let arms_1_256 = [(10, 1), (11, 2), (12, 128), (13, 254), (14, 255)];
    let arms_signed = [(10, -10), (11, -1), (12, 0), (13, 5), (14, 9)];

    for (name, source, expected, expected_table_len) in [
        (
            "opt_0_254",
            build_option_range_program("0..254", &arms_254, 256),
            option_range_expected(&arms_254, 256),
            6usize,
        ),
        (
            "opt_0_255",
            build_option_range_program("0..255", &arms_255, 256),
            option_range_expected(&arms_255, 256),
            6usize,
        ),
        (
            "opt_1_256",
            build_option_range_program("1..256", &arms_1_256, 256),
            option_range_expected(&arms_1_256, 256),
            6usize,
        ),
        (
            "opt_signed",
            build_option_range_program("-10..10", &arms_signed, 256),
            option_range_expected(&arms_signed, 256),
            6usize,
        ),
        (
            "tuple_pair",
            TUPLE_PAIR_PROGRAM.to_string(),
            tuple_pair_expected(),
            25usize,
        ),
    ] {
        let lowered = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let passed = scalar::passes(&lowered);
        assert_eq!(scalar::check(&passed), Ok(()), "{name} malformed");
        assert!(
            passed
                .data
                .iter()
                .any(|d| d.bytes.len() == expected_table_len && d.addresses.is_empty()),
            "{name} should emit 1-byte sentinel table of length {expected_table_len}, got {:?}",
            passed.data.iter().map(|d| d.bytes.len()).collect::<Vec<_>>()
        );
        let before = scalar::run(&lowered);
        let after = scalar::run(&passed);
        assert_eq!(before.status, 0, "{name}");
        assert_eq!(after, before, "{name} passes changed output");
        assert_eq!(String::from_utf8(after.stdout).unwrap(), expected, "{name}");
        for bytes in arm64_executables(&passed) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, 0, "{name} arm64");
            assert_eq!(String::from_utf8(ran.stdout).unwrap(), expected, "{name} arm64");
        }
    }

    // Exhaustive 255-value (1-byte sentinel = 255 -> 256-byte table) and
    // 256-value (all 256 bytes used -> 2-byte fallback -> 514-byte table)
    // across both `lower_single` and `lower_two`.
    for (name, n_some, two_dest, expected_bytes) in [
        ("full_255_single", 255, false, 256usize),
        ("full_255_two", 255, true, 256usize),
        ("fallback_256_single", 256, false, 257 * 2),
        ("fallback_256_two", 256, true, 257 * 2),
    ] {
        let program = build_full_n_scalar_program(n_some, two_dest);
        assert_eq!(scalar::check(&program), Ok(()), "{name} input malformed");
        assert_eq!(scalar::run(&program).status, 0, "{name} input failed");

        let removed = scalar::remove(program.clone());
        assert_eq!(scalar::check(&removed), Ok(()), "{name} removed malformed");
        assert!(
            removed
                .data
                .iter()
                .any(|d| d.bytes.len() == expected_bytes && d.addresses.is_empty()),
            "{name} expected table of {expected_bytes} bytes, got {:?}",
            removed.data.iter().map(|d| d.bytes.len()).collect::<Vec<_>>()
        );
        assert_eq!(scalar::run(&removed).status, 0, "{name} removed failed");
        for bytes in arm64_executables(&removed) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, 0, "{name} arm64 failed");
        }
    }
}

fn sentinel_option_runs_identically_on_runnable_targets() {
    let targets = runnable();
    let has_node = crate::webassembly::node();
    let arms_1_256 = [(10, 1), (11, 2), (12, 128), (13, 254), (14, 255)];
    let arms_signed = [(10, -10), (11, -1), (12, 0), (13, 5), (14, 9)];

    for (name, source, expected) in [
        ("color_try", COLOR_TRY_PROGRAM.to_string(), color_try_expected()),
        ("tuple_pair", TUPLE_PAIR_PROGRAM.to_string(), tuple_pair_expected()),
        (
            "opt_1_256",
            build_option_range_program("1..256", &arms_1_256, 256),
            option_range_expected(&arms_1_256, 256),
        ),
        (
            "opt_signed",
            build_option_range_program("-10..10", &arms_signed, 256),
            option_range_expected(&arms_signed, 256),
        ),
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

    for (n_some, two_dest) in [(255, false), (255, true), (256, false), (256, true)] {
        let removed = scalar::remove(build_full_n_scalar_program(n_some, two_dest));
        let said = scalar::run(&removed);
        assert_eq!(said.status, 0);
        for &target in &targets {
            scalar_runs_as(&removed, target, &said);
        }
        if has_node {
            crate::webassembly::agree(&removed);
        }
    }
}

/// Dense `match` arms returning negative integer constants (which parse as
/// `0 - n`) across a compact ASCII span lower to a static lookup table rather
/// than a binary-search branch chain, and agree with the evaluator on x86-64
/// and arm64 for all 256 byte values.
fn negative_constant_arms_lower_to_static_lookup_table() {
    let source = "\
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)

fn delta(b: Byte) -> i32 {
  match b {
    'L' { -1 }
    'R' { 1 }
    'U' { -10 }
    'D' { 10 }
    _ { 0 }
  }
}

fn main() <Console, Alloc> {
  mut acc: i64 = 0
  loop i in 0..256 {
    b: Byte = i
    acc = wrapping_add(wrapping_mul(acc, 31), delta(b))
  }
  print(\"{acc}\")
}
";
    let mut expected_acc: i64 = 0;
    for b in 0u8..=255 {
        let d: i64 = match b {
            b'L' => -1,
            b'R' => 1,
            b'U' => -10,
            b'D' => 10,
            _ => 0,
        };
        expected_acc = expected_acc.wrapping_mul(31).wrapping_add(d);
    }
    let expected = format!("{expected_acc}\n");

    let lowered = lower(source.as_bytes()).unwrap();
    let passed = scalar::passes(&lowered);
    assert_eq!(scalar::check(&passed), Ok(()));
    assert!(
        has_static_table_load(&passed),
        "negative-constant match should load from a static lookup table"
    );
    assert!(
        max_switch_arms(&passed) <= 2,
        "negative-constant match should have no multi-way switch after lookup lowering, got {}",
        max_switch_arms(&passed)
    );

    let before = scalar::run(&lowered);
    let after = scalar::run(&passed);
    assert_eq!(before.status, 0);
    assert_eq!(after, before);
    assert_eq!(String::from_utf8(after.stdout.clone()).unwrap(), expected);

    let mut saw_x86 = false;
    let mut saw_arm64 = false;
    for target in Target::ALL {
        let bytes = compile(source.as_bytes(), *target).unwrap();
        if aarch64::is_executable(&bytes) {
            let ran = aarch64::run(&bytes);
            assert_eq!(ran.status, 0);
            assert_eq!(String::from_utf8(ran.stdout).unwrap(), expected);
        }
        if let Some((machine, insns)) = machine_code::instructions(&bytes) {
            let indirect = insns.iter().filter(|i| i.kind == Kind::Indirect).count();
            assert_eq!(
                indirect, 0,
                "negative-constant match on {machine:?} should not use a jump table"
            );
            match machine {
                Machine::X86_64 => saw_x86 = true,
                Machine::Arm64 => saw_arm64 = true,
            }
        }
    }
    assert!(saw_x86 && saw_arm64, "checked both x86-64 and arm64 ELF");
}
