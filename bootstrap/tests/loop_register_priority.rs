//! Loop-depth priority in the register allocator: values used inside inner
//! loops stay in CPU registers ahead of cold or outer-scope values, reducing
//! stack loads and stores inside tight loop bodies on x86-64 and arm64.

use smith::scalar::{self, Binary, Bits, Builder, Compare, Type, Value};
use smith::target::Target;
use smith::target::alloc::{Home, Kinds, Registers, allocate_kinds};

use crate::Test;
use crate::aarch64;
use crate::machine_code::{self, Kind, Machine};
use crate::targets::{runnable, scalar_runs_as, write_all};

pub const MACHINE: &[Test] = &[
    (
        "inner_loop_values_stay_in_registers_when_surrounded_by_cold_locals",
        inner_loop_values_stay_in_registers_when_surrounded_by_cold_locals,
    ),
    (
        "inner_loop_values_stay_in_registers_across_a_cold_call",
        inner_loop_values_stay_in_registers_across_a_cold_call,
    ),
];

const X64_KINDS: Kinds = Kinds {
    ints: Registers {
        changed: 5,
        preserved: 6,
        passed: 5,
    },
    floats: Registers {
        changed: 13,
        preserved: 0,
        passed: 8,
    },
};

const ARM64_KINDS: Kinds = Kinds {
    ints: Registers {
        changed: 15,
        preserved: 10,
        passed: 15,
    },
    floats: Registers {
        changed: 21,
        preserved: 8,
        passed: 8,
    },
};

/// Whether an x86-64 instruction reads or writes the stack frame via `[rsp + ...]`.
fn is_x64_stack_access(bytes: &[u8]) -> bool {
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
    let Some(&opcode) = bytes.get(at) else {
        return false;
    };
    at += 1;
    let has_modrm = match opcode {
        0x0f => {
            let Some(&second) = bytes.get(at) else {
                return false;
            };
            at += 1;
            matches!(
                second,
                0x40..=0x4f | 0x90..=0x9f | 0xaf | 0xb6 | 0xb7 | 0xbe | 0xbf
            )
        }
        0x01 | 0x03 | 0x09 | 0x21 | 0x29 | 0x31 | 0x39 | 0x3b | 0x63 | 0x69 | 0x81 | 0x83
        | 0x85 | 0x88 | 0x89 | 0x8b | 0x8d | 0xc1 | 0xc6 | 0xc7 | 0xd3 | 0xf7 | 0xff => true,
        _ => false,
    };
    if !has_modrm {
        return false;
    }
    // `lea` computes an address and does not access memory.
    if opcode == 0x8d {
        return false;
    }
    let Some(&modrm) = bytes.get(at) else {
        return false;
    };
    let mode = modrm >> 6;
    let rm = modrm & 7;
    if mode == 3 || rm != 4 {
        return false;
    }
    let Some(&sib) = bytes.get(at + 1) else {
        return false;
    };
    // Base register is rsp when SIB.base == 4 and REX.B == 0.
    (sib & 7) == 4 && (rex & 1) == 0
}

/// Whether an arm64 instruction loads or stores the stack frame via `[sp, ...]`.
fn is_arm64_stack_access(bytes: &[u8]) -> bool {
    let w = u32::from_le_bytes(bytes.try_into().unwrap());
    let rn = (w >> 5) & 0x1f;
    // Unsigned-offset ldr/str/ldrb/strb/ldrh/strh with base sp (31).
    (w & 0x3b00_0000) == 0x3900_0000 && rn == 31
}

/// Counts stack-frame memory accesses in the innermost (shortest) loop of an
/// ELF executable, where a loop is bounded by a backward jump or branch.
fn stack_accesses_in_innermost_loop(file: &[u8]) -> Option<(Machine, usize)> {
    let (machine, found) = machine_code::instructions(file)?;
    let (from, to) = found
        .iter()
        .filter_map(|i| match i.kind {
            Kind::Jump(to) | Kind::Branch(to) if to < i.at => Some((to, i.at)),
            _ => None,
        })
        .min_by_key(|&(from, to)| to - from)?;
    let accesses = found
        .iter()
        .filter(|i| {
            from <= i.at && i.at <= to && {
                let bytes = &file[i.at..i.at + i.len];
                match machine {
                    Machine::X86_64 => is_x64_stack_access(bytes),
                    Machine::Arm64 => is_arm64_stack_access(bytes),
                }
            }
        })
        .count();
    Some((machine, accesses))
}

struct GridCase {
    program: scalar::Program,
    hot_values: Vec<Value>,
    cold_values: Vec<Value>,
}

/// Builds a nested 2D grid-scan function surrounded by `cold_count` cold
/// outer-scope values that are live across both loops and summed only after
/// the loops finish. When `exit_before_inner` is true, the exit block is
/// placed before the inner loop blocks (as loop lowering does).
fn nested_grid_scan(cold_count: usize, exit_before_inner: bool) -> GridCase {
    let u64_t = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let mut cold_values = Vec::with_capacity(cold_count);
    let mut seed = b.int(Bits::B64, 0x9e37_79b9_7f4a_7c15);
    let step = b.int(Bits::B64, 0x517c_c1b7_2722_0a95);
    for _ in 0..cold_count {
        seed = b.binary(Binary::Add, seed, step);
        cold_values.push(seed);
    }
    let width = b.int(Bits::B64, 7);
    let height = b.int(Bits::B64, 5);
    let mix = b.int(Bits::B64, 0x2545_f491_4f6c_dd1d);
    let zero = b.int(Bits::B64, 0);

    let (outer_head, outer_params) = b.block(&[u64_t, u64_t]);
    let (done, done_params) = if exit_before_inner {
        b.block(&[u64_t])
    } else {
        (0, Vec::new())
    };
    let (inner_head, inner_params) = b.block(&[u64_t, u64_t]);
    let (inner_body, _) = b.block(&[]);
    let (outer_latch, _) = b.block(&[]);
    let (done, done_params) = if exit_before_inner {
        (done, done_params)
    } else {
        b.block(&[u64_t])
    };

    let y = outer_params[0];
    let outer_acc = outer_params[1];
    let x = inner_params[0];
    let inner_acc = inner_params[1];

    b.jump(outer_head, vec![zero, zero]);

    b.at(outer_head);
    let y_done = b.compare(Compare::LessU, y, height);
    b.switch(
        y_done,
        vec![(done, vec![outer_acc]), (inner_head, vec![zero, outer_acc])],
    );

    b.at(inner_head);
    let x_more = b.compare(Compare::LessU, x, width);
    b.switch(x_more, vec![(outer_latch, vec![]), (inner_body, vec![])]);

    b.at(inner_body);
    let row = b.binary(Binary::Mul, y, width);
    let idx = b.binary(Binary::Add, row, x);
    let hashed = b.binary(Binary::Xor, idx, mix);
    let next_acc = b.binary(Binary::Add, inner_acc, hashed);
    let one_in = b.int(Bits::B64, 1);
    let next_x = b.binary(Binary::Add, x, one_in);
    b.jump(inner_head, vec![next_x, next_acc]);

    b.at(outer_latch);
    let one_out = b.int(Bits::B64, 1);
    let next_y = b.binary(Binary::Add, y, one_out);
    b.jump(outer_head, vec![next_y, inner_acc]);

    b.at(done);
    let mut total = done_params[0];
    for &c in &cold_values {
        total = b.binary(Binary::Add, total, c);
    }
    // Also read `mix` at the end so its last use is as late as the cold locals.
    total = b.binary(Binary::Xor, total, mix);
    write_all(&mut b, &[u64_t], &[total]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    };
    assert_eq!(scalar::check(&program), Ok(()));
    GridCase {
        program,
        hot_values: vec![x, inner_acc, width, mix, next_x, next_acc],
        cold_values,
    }
}

fn inner_loop_values_stay_in_registers_when_surrounded_by_cold_locals() {
    let targets = runnable();
    for exit_before_inner in [true, false] {
        // 28 cold locals force spilling on both x86-64 (11 regs) and arm64 (25 regs).
        let case = nested_grid_scan(28, exit_before_inner);
        let f = &case.program.functions[0];
        let homeless = vec![false; f.types.len()];
        for (name, kinds) in [("x86-64", X64_KINDS), ("arm64", ARM64_KINDS)] {
            let alloc = allocate_kinds(f, kinds, &homeless);
            for &v in &case.hot_values {
                assert!(
                    matches!(alloc.homes[v.0], Home::Register(_)),
                    "{name} (exit_before_inner={exit_before_inner}): hot inner-loop value {v:?} spilled to {:?}",
                    alloc.homes[v.0]
                );
            }
            let cold_spilled = case
                .cold_values
                .iter()
                .filter(|v| matches!(alloc.homes[v.0], Home::Frame(_)))
                .count();
            assert!(
                cold_spilled > 0,
                "{name}: expected cold outer-scope values to spill"
            );
        }

        let said = scalar::run(&case.program);
        let mut checked_machines = 0;
        for target in Target::ALL {
            let bytes = target.emit(&case.program);
            if let Some((machine, accesses)) = stack_accesses_in_innermost_loop(&bytes) {
                assert_eq!(
                    accesses, 0,
                    "{machine:?} (exit_before_inner={exit_before_inner}): expected 0 stack accesses in innermost loop, got {accesses}"
                );
                checked_machines += 1;
            }
            if aarch64::is_executable(&bytes) {
                let result = aarch64::run(&bytes);
                assert_eq!(
                    (result.stdout, result.status),
                    (said.stdout.clone(), said.status)
                );
            }
        }
        assert!(
            checked_machines >= 2,
            "expected both x86-64 and arm64 ELF targets to be inspected"
        );
        for &target in &targets {
            scalar_runs_as(&case.program, target, &said);
        }
    }
}

/// Builds a program with a helper function called in the outer loop, surrounded
/// by cold outer-scope locals that are live across the call, while a tight
/// inner loop uses loop-invariant values that also cross the call.
fn inner_loop_values_stay_in_registers_across_a_cold_call() {
    let u64_t = Type::Int(Bits::B64);

    // Helper function `mix(a: u64) -> u64`.
    let mut helper = Builder::new();
    let a = helper.params(&[u64_t])[0];
    let k = helper.int(Bits::B64, 0x9e37_79b9_7f4a_7c15);
    let r = helper.binary(Binary::Xor, a, k);
    helper.ret(vec![r]);
    let helper_fn = helper.finish(&[u64_t]);

    // Main function with 14 cold locals live across the outer call and inner loop.
    let mut b = Builder::new();
    let mut cold_values = Vec::new();
    let mut cur = b.int(Bits::B64, 17);
    let delta = b.int(Bits::B64, 31);
    for _ in 0..14 {
        cur = b.binary(Binary::Add, cur, delta);
        cold_values.push(cur);
    }
    let width = b.int(Bits::B64, 9);
    let height = b.int(Bits::B64, 4);
    let mask = b.int(Bits::B64, 0xff);
    let zero = b.int(Bits::B64, 0);

    let (outer_head, outer_params) = b.block(&[u64_t, u64_t]);
    let (done, done_params) = b.block(&[u64_t]);
    let (outer_call, _) = b.block(&[]);
    let (inner_head, inner_params) = b.block(&[u64_t, u64_t]);
    let (inner_body, _) = b.block(&[]);
    let (outer_latch, _) = b.block(&[]);

    let y = outer_params[0];
    let outer_acc = outer_params[1];
    let x = inner_params[0];
    let inner_acc = inner_params[1];

    b.jump(outer_head, vec![zero, zero]);

    b.at(outer_head);
    let y_more = b.compare(Compare::LessU, y, height);
    b.switch(
        y_more,
        vec![(done, vec![outer_acc]), (outer_call, vec![])],
    );

    b.at(outer_call);
    let mixed = b.call(0, vec![outer_acc], &[u64_t])[0];
    b.jump(inner_head, vec![zero, mixed]);

    b.at(inner_head);
    let x_more = b.compare(Compare::LessU, x, width);
    b.switch(x_more, vec![(outer_latch, vec![]), (inner_body, vec![])]);

    b.at(inner_body);
    let masked = b.binary(Binary::And, x, mask);
    let next_acc = b.binary(Binary::Add, inner_acc, masked);
    let one_in = b.int(Bits::B64, 1);
    let next_x = b.binary(Binary::Add, x, one_in);
    b.jump(inner_head, vec![next_x, next_acc]);

    b.at(outer_latch);
    let one_out = b.int(Bits::B64, 1);
    let next_y = b.binary(Binary::Add, y, one_out);
    b.jump(outer_head, vec![next_y, inner_acc]);

    b.at(done);
    let mut total = done_params[0];
    for &c in &cold_values {
        total = b.binary(Binary::Add, total, c);
    }
    write_all(&mut b, &[u64_t], &[total]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![helper_fn, b.finish(&[])],
        main: 1,
    };
    assert_eq!(scalar::check(&program), Ok(()));

    let f = &program.functions[1];
    let homeless = vec![false; f.types.len()];
    let hot_values = [x, inner_acc, width, mask, next_x, next_acc];
    for (name, kinds) in [("x86-64", X64_KINDS), ("arm64", ARM64_KINDS)] {
        let alloc = allocate_kinds(f, kinds, &homeless);
        for &v in &hot_values {
            assert!(
                matches!(alloc.homes[v.0], Home::Register(_)),
                "{name}: hot inner-loop value {v:?} spilled across call to {:?}",
                alloc.homes[v.0]
            );
        }
    }

    let said = scalar::run(&program);
    for target in Target::ALL {
        let bytes = target.emit(&program);
        if let Some((machine, accesses)) = stack_accesses_in_innermost_loop(&bytes) {
            assert_eq!(
                accesses, 0,
                "{machine:?}: expected 0 stack accesses in innermost loop across call, got {accesses}"
            );
        }
        if aarch64::is_executable(&bytes) {
            let result = aarch64::run(&bytes);
            assert_eq!(
                (result.stdout, result.status),
                (said.stdout.clone(), said.status)
            );
        }
    }
    for target in runnable() {
        scalar_runs_as(&program, target, &said);
    }
}
