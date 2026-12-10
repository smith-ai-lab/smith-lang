//! `std.secret`: `Secret[T]`, a value whose timing must not depend on its
//! contents, cannot steer a branch, be an index, divide, or format, and every
//! operation lowers to branch-free instructions preserved across all passes.

use smith::scalar::{Binary, Bits, Builder, Compare, End, Op, Type, passes, run};
use smith::target::Target;
use smith::{check, lower};

use crate::Test;
use crate::machine_code::{self, Kind, Machine};

pub const ONCE: &[Test] = &[
    (
        "secret_same_of_secret_md_compiles_and_matches_equality",
        secret_same_of_secret_md_compiles_and_matches_equality,
    ),
    (
        "secret_operations_produce_exact_results_across_widths",
        secret_operations_produce_exact_results_across_widths,
    ),
    (
        "secret_refuses_branching_indexing_division_and_formatting",
        secret_refuses_branching_indexing_division_and_formatting,
    ),
    (
        "secret_scalar_ir_and_machine_code_have_no_branches_or_secret_loads",
        secret_scalar_ir_and_machine_code_have_no_branches_or_secret_loads,
    ),
    (
        "secret_choose_is_never_turned_into_a_jump_by_passes",
        secret_choose_is_never_turned_into_a_jump_by_passes,
    ),
    (
        "secret_is_zero_in_byte_loop_does_not_ice_in_unroll",
        secret_is_zero_in_byte_loop_does_not_ice_in_unroll,
    ),
    (
        "secret_slice_reveal_preserves_length_and_elements",
        secret_slice_reveal_preserves_length_and_elements,
    ),
];

fn run_output(source: &str) -> String {
    let program = passes(&lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!("expected program to compile, got errors:\n{e:#?}\n\n{source}")
    }));
    let out = run(&program);
    String::from_utf8(out.stdout).expect("utf-8 stdout")
}

fn assert_refused(label: &str, source: &str) {
    assert!(
        check(source.as_bytes()).is_err(),
        "expected `{label}` to be refused, but it compiled:\n{source}"
    );
}

/// `same` from `knowledge/library/secret.md` compiles and returns `true`
/// exactly when two `Secret[[32]Byte]` arrays are equal.
fn secret_same_of_secret_md_compiles_and_matches_equality() {
    let source = r#"use std.bits (bit_or, bit_xor)
use std.console (Console, print)
use std.secret (Secret, is_zero, reveal, secret)

fn same(a: Secret[[32]Byte], b: Secret[[32]Byte]) -> bool {
  mut diff: Secret[Byte] = secret(0)
  loop i in 0..32 { diff = bit_or(diff, bit_xor(a[i], b[i])) }
  reveal(is_zero(diff))
}

fn main() <Console, Alloc> {
  z: [32]Byte = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
  ]
  k1: [32]Byte = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32
  ]
  k2: [32]Byte = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32
  ]
  diff_first: [32]Byte = [
    0, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32
  ]
  diff_mid: [32]Byte = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 17,
    17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32
  ]
  diff_last: [32]Byte = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 33
  ]
  print("{same(secret(z), secret(z))}")
  print("{same(secret(k1), secret(k2))}")
  print("{same(secret(k1), secret(diff_first))}")
  print("{same(secret(k1), secret(diff_mid))}")
  print("{same(secret(k1), secret(diff_last))}")
}
"#;
    assert_eq!(run_output(source), "true\ntrue\nfalse\nfalse\nfalse\n");
}

/// Every operation `secret.md` gives `Secret[T]` works across whole-number
/// widths and produces the expected value when revealed.
fn secret_operations_produce_exact_results_across_widths() {
    let source = r#"use std.bits (bit_and, bit_not, bit_or, bit_xor, shift_left, shift_right)
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul, wrapping_shift_left, wrapping_sub)
use std.secret (Secret, is_zero, reveal, secret, select)

fn main() <Console, Alloc> {
  a: Secret[Byte] = secret(250)
  b: Secret[Byte] = secret(10)
  c20: Secret[Byte] = secret(20)
  c1: Secret[Byte] = secret(1)
  c0: Secret[Byte] = secret(0)
  c7: Secret[Byte] = secret(7)
  c42: Secret[Byte] = secret(42)
  c99: Secret[Byte] = secret(99)
  c80: Secret[Byte] = secret(0x80)
  print("{reveal(wrapping_add(a, b))}")
  print("{reveal(wrapping_sub(b, a))}")
  print("{reveal(wrapping_mul(c20, c20))}")
  print("{reveal(wrapping_shift_left(c1, 7))}")

  x: Secret[Byte] = secret(0xF0)
  y: Secret[Byte] = secret(0x3C)
  print("{reveal(bit_and(x, y))}")
  print("{reveal(bit_or(x, y))}")
  print("{reveal(bit_xor(x, y))}")
  print("{reveal(bit_not(c0))}")
  print("{reveal(shift_left(c1, 4))}")
  print("{reveal(shift_right(c80, 3))}")

  print("{reveal(is_zero(c0))}")
  print("{reveal(is_zero(c7))}")
  print("{reveal(select(is_zero(c0), c42, c99))}")
  print("{reveal(select(is_zero(c1), c42, c99))}")

  s64: Secret[i64] = secret(-4)
  ten64: Secret[i64] = secret(10)
  print("{reveal(wrapping_add(s64, ten64))}")
  print("{reveal(shift_right(s64, 1))}")
}
"#;
    assert_eq!(
        run_output(source),
        "4\n16\n144\n128\n48\n252\n204\n255\n16\n16\ntrue\nfalse\n42\n99\n6\n-2\n"
    );
}

/// `leaks` of `secret.md` and every forbidden use of `Secret` are refused.
fn secret_refuses_branching_indexing_division_and_formatting() {
    // `leaks` from `secret.md`: no Eq.
    assert_refused(
        "leaks (==)",
        "use std.secret (Secret, secret)\nfn leaks(key: Secret[Byte], guess: Byte) -> bool { key == secret(guess) }\nfn main() { _ = leaks(secret(1), 1) }\n",
    );
    // No Ord (<).
    assert_refused(
        "ordering (<)",
        "use std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> bool { a < b }\nfn main() { _ = f(secret(1), secret(2)) }\n",
    );
    // Refused as index into an array.
    assert_refused(
        "array index",
        "use std.secret (Secret, secret)\nfn f(table: [4]Byte, key: Secret[Byte]) -> Byte { table[key] }\nfn main() { _ = f([1, 2, 3, 4], secret(0)) }\n",
    );
    // Refused as index into a List.
    assert_refused(
        "list index",
        "use std.secret (Secret, secret)\nfn f(table: List[Byte], key: Secret[Byte]) -> Byte { table[key] }\nfn main() <Alloc> { _ = f([1, 2, 3, 4], secret(0)) }\n",
    );
    // Refused as index into a Secret array.
    assert_refused(
        "secret array indexed by secret",
        "use std.secret (Secret, secret)\nfn f(table: Secret[[4]Byte], key: Secret[Byte]) -> Secret[Byte] { table[key] }\nfn main() { _ = f(secret([1, 2, 3, 4]), secret(0)) }\n",
    );
    // Refused as condition of `if`.
    assert_refused(
        "if condition (Secret[bool])",
        "use std.secret (Secret, is_zero, secret)\nfn f(k: Secret[Byte]) -> Byte { if is_zero(k) { 1 } else { 0 } }\nfn main() { _ = f(secret(0)) }\n",
    );
    // Refused as value of `match`.
    assert_refused(
        "match scrutinee (Secret[bool])",
        "use std.secret (Secret, is_zero, secret)\nfn f(k: Secret[Byte]) -> Byte {\n  match is_zero(k) {\n    .true { 1 }\n    .false { 0 }\n  }\n}\nfn main() { _ = f(secret(0)) }\n",
    );
    // Refused as end of `loop`.
    assert_refused(
        "loop bound",
        "use std.secret (Secret, secret)\nfn f(k: Secret[Byte]) {\n  loop i in 0..k { }\n}\nfn main() { f(secret(3)) }\n",
    );
    // Refused in division and remainder (`/` and `%`).
    assert_refused(
        "division (/)",
        "use std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { a / b }\nfn main() { _ = f(secret(6), secret(2)) }\n",
    );
    assert_refused(
        "remainder (%)",
        "use std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { a % b }\nfn main() { _ = f(secret(6), secret(2)) }\n",
    );
    // Refused in wrapping_div and wrapping_rem.
    assert_refused(
        "wrapping_div",
        "use std.int (wrapping_div)\nuse std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { wrapping_div(a, b) }\nfn main() { _ = f(secret(6), secret(2)) }\n",
    );
    assert_refused(
        "wrapping_rem",
        "use std.int (wrapping_rem)\nuse std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { wrapping_rem(a, b) }\nfn main() { _ = f(secret(6), secret(2)) }\n",
    );
    // Refused in string interpolation (`Fmt`).
    assert_refused(
        "string interpolation",
        "use std.console (Console, print)\nuse std.secret (Secret, secret)\nfn main() <Console, Alloc> {\n  s: Secret[Byte] = secret(42)\n  print(\"{s}\")\n}\n",
    );
    // Refused in `Repr`.
    assert_refused(
        "Repr",
        "use std.secret (Secret, secret)\nfn f(s: Secret[Byte]) -> str <Alloc> { Repr.repr(s) }\nfn main() <Alloc> { _ = f(secret(42)) }\n",
    );
    // Refused in wrapping_div and wrapping_rem inside `requires` contracts too.
    assert_refused(
        "wrapping_div in requires",
        "use std.int (wrapping_div)\nuse std.secret (Secret, reveal, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Byte\n  requires reveal(wrapping_div(a, b)) == 0\n{\n  reveal(a)\n}\nfn main() { _ = f(secret(0), secret(1)) }\n",
    );
    assert_refused(
        "wrapping_rem in requires",
        "use std.int (wrapping_rem)\nuse std.secret (Secret, reveal, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Byte\n  requires reveal(wrapping_rem(a, b)) == 0\n{\n  reveal(a)\n}\nfn main() { _ = f(secret(0), secret(1)) }\n",
    );
    assert_refused(
        "Wrapping.wrapping_div in requires",
        "use std.secret (Secret, reveal, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Byte\n  requires reveal(Wrapping.wrapping_div(a, b)) == 0\n{\n  reveal(a)\n}\nfn main() { _ = f(secret(0), secret(1)) }\n",
    );
    // Refused in saturating_add, saturating_sub, saturating_mul.
    assert_refused(
        "saturating_add",
        "use std.int (saturating_add)\nuse std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { saturating_add(a, b) }\nfn main() { _ = f(secret(1), secret(2)) }\n",
    );
    assert_refused(
        "saturating_sub",
        "use std.int (saturating_sub)\nuse std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { saturating_sub(a, b) }\nfn main() { _ = f(secret(2), secret(1)) }\n",
    );
    assert_refused(
        "saturating_mul",
        "use std.int (saturating_mul)\nuse std.secret (Secret, secret)\nfn f(a: Secret[Byte], b: Secret[Byte]) -> Secret[Byte] { saturating_mul(a, b) }\nfn main() { _ = f(secret(2), secret(3)) }\n",
    );
    // Refused on nested Secret[Secret[T]] in is_zero.
    assert_refused(
        "nested is_zero(secret(secret(0)))",
        "use std.secret (Secret, is_zero, secret)\nfn f(x: Byte) -> Secret[bool] { is_zero(secret(secret(x))) }\nfn main() { _ = f(0) }\n",
    );
    // Private field cannot be read or constructed directly outside `std.secret`.
    assert_refused(
        "private field read",
        "use std.secret (Secret, secret)\nfn f(s: Secret[Byte]) -> Byte { s.value }\nfn main() { _ = f(secret(1)) }\n",
    );
    assert_refused(
        "private field construct",
        "use std.secret (Secret)\nfn main() {\n  v: Byte = 1\n  _ = Secret(value: v)\n}\n",
    );
}

/// For `select`, `is_zero`, and every wrapping/bit operation on `Secret`,
/// the optimized scalar IR holds zero switches and zero loads, keeps the
/// `secret: true` flag on the secret instructions, and both x86-64 and arm64
/// executables hold zero conditional branches and zero indirect jumps.
fn secret_scalar_ir_and_machine_code_have_no_branches_or_secret_loads() {
    let ops: &[(&str, bool, bool)] = &[
        ("select", true, true),
        ("is_zero", false, true),
        ("wrapping_add", false, false),
        ("wrapping_sub", false, false),
        ("wrapping_mul", false, false),
        ("wrapping_shift_left", false, false),
        ("bit_and", false, false),
        ("bit_or", false, false),
        ("bit_xor", false, false),
        ("bit_not", false, false),
        ("shift_left", false, false),
        ("shift_right", false, false),
    ];

    // Baseline program with the exact same `Exit` / `main` wrapper and no
    // secret operations, so any runtime prologue/epilogue branches are
    // accounted for and every secret operation must add 0 conditional branches.
    let baseline_source = "use std.console (Console)\n\
         struct Code { v: Byte }\n\
         impl Exit[Code] {\n\
           fn exit(value: Code) -> u8 <Console, Alloc> { value.v }\n\
         }\n\
         fn op(x: Byte, y: Byte) -> Byte {\n\
           x\n\
         }\n\
         fn main() -> Code {\n\
           Code(v: op(11, 22))\n\
         }\n";
    let baseline_program = passes(&lower(baseline_source.as_bytes()).expect("baseline compiles"));
    let baseline_counts: Vec<(Target, usize, usize, usize)> = Target::ALL
        .iter()
        .copied()
        .filter_map(|target| {
            let elf = target.emit(&baseline_program);
            let (_, insns) = machine_code::instructions(&elf)?;
            let branches = insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::Branch(_)))
                .count();
            let cmovs = insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::ConditionalMove))
                .count();
            let setccs = insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::SetCondition))
                .count();
            Some((target, branches, cmovs, setccs))
        })
        .collect();
    assert!(
        baseline_counts.len() >= 2,
        "expected both x86-64 and arm64 ELF targets in Target::ALL"
    );

    for &(name, needs_cmov, needs_setcc) in ops {
        let body = match name {
            "select" => "select(is_zero(a), a, b)",
            "is_zero" => "is_zero(a)",
            "wrapping_add" => "wrapping_add(a, b)",
            "wrapping_sub" => "wrapping_sub(a, b)",
            "wrapping_mul" => "wrapping_mul(a, b)",
            "wrapping_shift_left" => "wrapping_shift_left(a, 3)",
            "bit_and" => "bit_and(a, b)",
            "bit_or" => "bit_or(a, b)",
            "bit_xor" => "bit_xor(a, b)",
            "bit_not" => "bit_not(a)",
            "shift_left" => "shift_left(a, 3)",
            "shift_right" => "shift_right(a, 3)",
            _ => unreachable!(),
        };
        let is_zero_only = name == "is_zero";
        let source = if is_zero_only {
            "use std.console (Console)\n\
             use std.secret (Secret, is_zero, reveal, secret)\n\
             struct Code { v: Byte }\n\
             impl Exit[Code] {\n\
               fn exit(value: Code) -> u8 <Console, Alloc> { value.v }\n\
             }\n\
             fn op(x: Byte) -> bool {\n\
               reveal(is_zero(secret(x)))\n\
             }\n\
             fn main() -> Code {\n\
               if op(11) { Code(v: 1) } else { Code(v: 0) }\n\
             }\n"
                .to_string()
        } else {
            format!(
                "use std.bits (bit_and, bit_not, bit_or, bit_xor, shift_left, shift_right)\n\
                 use std.console (Console)\n\
                 use std.int (wrapping_add, wrapping_mul, wrapping_shift_left, wrapping_sub)\n\
                 use std.secret (Secret, is_zero, reveal, secret, select)\n\
                 struct Code {{ v: Byte }}\n\
                 impl Exit[Code] {{\n\
                   fn exit(value: Code) -> u8 <Console, Alloc> {{ value.v }}\n\
                 }}\n\
                 fn op(x: Byte, y: Byte) -> Byte {{\n\
                   a: Secret[Byte] = secret(x)\n\
                   b: Secret[Byte] = secret(y)\n\
                   reveal({body})\n\
                 }}\n\
                 fn main() -> Code {{\n\
                   Code(v: op(11, 22))\n\
                 }}\n"
            )
        };

        let program = passes(&lower(source.as_bytes()).unwrap_or_else(|e| {
            panic!("failed to compile `{name}`:\n{e:#?}\n\n{source}")
        }));

        // Check optimized scalar IR:
        // - Must retain at least one `secret: true` op.
        // - For every non-`is_zero` program (no `if` in `main`), zero `End::Switch`
        //   and zero `Op::Load` anywhere in the program.
        let secret_ops: usize = program
            .functions
            .iter()
            .flat_map(|f| f.blocks.iter())
            .flat_map(|b| b.instructions.iter())
            .filter(|i| i.op.is_secret())
            .count();
        assert!(
            secret_ops > 0,
            "`{name}` lost its secret IR instruction during optimization: {program:#?}"
        );
        let loads: usize = program
            .functions
            .iter()
            .flat_map(|f| f.blocks.iter())
            .flat_map(|b| b.instructions.iter())
            .filter(|i| matches!(i.op, Op::Load { .. }))
            .count();
        assert_eq!(
            loads, 0,
            "`{name}` emitted unexpected Op::Load in optimized IR: {program:#?}"
        );
        if !is_zero_only {
            let switches: usize = program
                .functions
                .iter()
                .flat_map(|f| f.blocks.iter())
                .filter(|b| matches!(b.end, End::Switch { .. }))
                .count();
            assert_eq!(
                switches, 0,
                "`{name}` emitted End::Switch in optimized IR: {program:#?}"
            );
        }

        // Inspect emitted x86-64 and arm64 machine code against baseline.
        for &(target, base_branches, base_cmovs, base_setccs) in &baseline_counts {
            let elf = target.emit(&program);
            let (machine, insns) =
                machine_code::instructions(&elf).expect("ELF machine code decoded");
            assert!(matches!(machine, Machine::X86_64 | Machine::Arm64));
            let indirects = insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::Indirect))
                .count();
            assert_eq!(
                indirects, 0,
                "`{name}` on {target:?} emitted an indirect jump"
            );
            let branches = insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::Branch(_)))
                .count();
            assert_eq!(
                branches, base_branches,
                "`{name}` on {target:?} added conditional branch(es) over baseline ({branches} vs {base_branches})"
            );
            if needs_cmov {
                let cmovs = insns
                    .iter()
                    .filter(|i| matches!(i.kind, Kind::ConditionalMove))
                    .count();
                assert!(
                    cmovs > base_cmovs,
                    "`{name}` on {target:?} did not emit a conditional move (cmov/csel): {cmovs} vs baseline {base_cmovs}"
                );
            }
            if needs_setcc && is_zero_only {
                let setccs = insns
                    .iter()
                    .filter(|i| matches!(i.kind, Kind::SetCondition))
                    .count();
                let cmovs = insns
                    .iter()
                    .filter(|i| matches!(i.kind, Kind::ConditionalMove))
                    .count();
                assert!(
                    setccs > base_setccs || cmovs > base_cmovs,
                    "`{name}` on {target:?} did not emit setcc/cset or cmov/csel: setcc={setccs} (base {base_setccs}), cmov={cmovs} (base {base_cmovs})"
                );
            }
        }
    }
}

/// Regression test: no pass (sink, thread, fold) may turn a secret `Choose`
/// into a branch or eliminate it, whereas the exact same non-secret `Choose`
/// IS optimized away by `sink` / `fold`.
fn secret_choose_is_never_turned_into_a_jump_by_passes() {
    let build = |secret: bool| {
        let mut b = Builder::new();
        let params = b.params(&[Type::Int(Bits::B64), Type::Int(Bits::B64)]);
        let (x, y) = (params[0], params[1]);
        let zero = b.int(Bits::B64, 0);
        let cond = if secret {
            b.secret_compare(Compare::Equal, x, zero)
        } else {
            b.compare(Compare::Equal, x, zero)
        };
        let chosen = if secret {
            b.secret_choose(cond, x, y)
        } else {
            b.choose(cond, x, y)
        };
        // Feed `cond` into a Switch whose arms use `chosen`: `sink` turns a
        // non-secret Choose into arm-specific values (eliminating the Choose),
        // but MUST NOT touch a secret Choose!
        let (then_b, _) = b.block(&[]);
        let (else_b, _) = b.block(&[]);
        b.switch(cond, vec![(else_b, vec![]), (then_b, vec![])]);

        b.at(then_b);
        let one = b.int(Bits::B64, 1);
        let r1 = b.binary(Binary::Add, chosen, one);
        b.ret(vec![r1]);

        b.at(else_b);
        let two = b.int(Bits::B64, 2);
        let r2 = b.binary(Binary::Add, chosen, two);
        b.ret(vec![r2]);

        smith::scalar::Program {
            functions: vec![b.finish(&[Type::Int(Bits::B64)])],
            main: 0,
            data: Vec::new(),
        }
    };

    let has_original_choose = |p: &smith::scalar::Program| {
        p.functions[0]
            .blocks
            .iter()
            .flat_map(|blk| blk.instructions.iter())
            .any(|i| {
                matches!(
                    i.op,
                    Op::Choose {
                        then,
                        otherwise,
                        ..
                    } if then == smith::scalar::Value(0) && otherwise == smith::scalar::Value(1)
                )
            })
    };

    let secret_opt = passes(&build(true));
    assert!(
        has_original_choose(&secret_opt),
        "a pass eliminated or sunk a secret Choose:\n{secret_opt:#?}"
    );

    let plain_opt = passes(&build(false));
    assert!(
        !has_original_choose(&plain_opt),
        "expected passes to sink a non-secret Choose (regression check):\n{plain_opt:#?}"
    );
}

/// Regression test: a countable byte loop whose condition uses `is_zero` on a
/// `Secret[Byte]` produces a `secret: true` `Op::Compare`, which `unroll`'s
/// `can_lower_mask` must decline rather than hitting `unreachable!` in
/// `emit_mask`.
fn secret_is_zero_in_byte_loop_does_not_ice_in_unroll() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.secret (is_zero, reveal, secret)

fn count_zeros(xs: List[Byte]) -> u64 {
  mut count: u64 = 0
  loop i in 0..xs.size {
    if reveal(is_zero(secret(xs[i]))) {
      count = wrapping_add(count, 1)
    }
  }
  count
}

fn main() <Console, Alloc> {
  xs: List[Byte] = [
    0, 1, 2, 0, 3, 4, 5, 0, 6, 7, 8, 9, 0, 10, 11, 12,
    13, 0, 14, 15, 16, 17, 18, 19, 20, 0, 21, 22, 23, 24, 25, 0
  ]
  print("{count_zeros(xs)}")
}
"#;
    assert_eq!(run_output(source), "7\n");
}

/// Regression test: `reveal(secret(slice))` on a `Secret[Slice[Byte]]` reads
/// the inner slice (not `.size`) with matching length and elements, and
/// `proof.rs` propagates `Secret[Slice[Byte]]` argument sizes to callees.
fn secret_slice_reveal_preserves_length_and_elements() {
    let source = r#"use std.console (Console, print)
use std.secret (Secret, reveal, secret)

fn first_byte(s: Secret[Slice[Byte]]) -> Secret[Byte]
  requires s.size > 0
{
  s[0]
}

fn main() <Console, Alloc> {
  raw: Slice[Byte] = [10, 20, 30, 40, 50]
  wrapped: Secret[Slice[Byte]] = secret(raw)
  revealed = reveal(wrapped)
  print("{revealed.size}")
  loop i in 0..revealed.size {
    print("{revealed[i]}")
  }
  if wrapped.size > 0 {
    print("{reveal(first_byte(wrapped))}")
  }
}
"#;
    assert_eq!(run_output(source), "5\n10\n20\n30\n40\n50\n10\n");
}
