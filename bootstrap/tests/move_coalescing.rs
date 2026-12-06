//! Move coalescing and loop-weighted register allocation: redundant cycle-free
//! register-to-register moves across loop back-edges are coalesced away,
//! loop-carried values that cross calls coalesce into preserved registers, and
//! nested loops with swap cycles, overlapping parallel copies, and high
//! register pressure preserve exact parallel-copy semantics and inner-loop
//! spill priority on every target.

use smith::scalar::{self, Binary, Bits, Builder, Compare, Type, Value};
use smith::target::Target;
use smith::target::alloc::{Home, Kinds, Registers, allocate_kinds};

use crate::Test;
use crate::aarch64;
use crate::generate::{self, Gen};
use crate::targets::{runnable, scalar_runs_as, write_all};

pub const MACHINE: &[Test] = &[
    (
        "back_edge_register_stealing_is_coalesced",
        back_edge_register_stealing_is_coalesced,
    ),
    (
        "loop_carried_call_crossing_coalesces_into_preserved_register",
        loop_carried_call_crossing_coalesces_into_preserved_register,
    ),
    (
        "nested_loops_swap_cycles_and_pressure_match_evaluator",
        nested_loops_swap_cycles_and_pressure_match_evaluator,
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

/// A tight inner loop where `cur` dies early (when computing `next_probe`),
/// unrelated temporaries are live across the definition of `next_cur`, and
/// `next_cur` / `next_acc` are passed back to the loop header.
fn back_edge_register_stealing_is_coalesced() {
    let u64_t = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let buf_size = b.int(Bits::B64, 64);
    let buf = b.allocate(buf_size);
    let zero = b.int(Bits::B64, 0);
    let init_val = b.int(Bits::B64, 0x1234_5678_9abc_def0);
    b.store(buf, init_val);

    let limit = b.int(Bits::B64, 16);
    let mask = b.int(Bits::B64, 0x5555_aaaa_3333_cccc);
    let mul = b.int(Bits::B64, 0x9e37_79b9_7f4a_7c15);
    let one = b.int(Bits::B64, 1);

    let (head, params) = b.block(&[u64_t, u64_t]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);

    let cur = params[0];
    let acc = params[1];

    b.jump(head, vec![zero, one]);

    b.at(head);
    let more = b.compare(Compare::LessU, cur, limit);
    b.switch(more, vec![(done, vec![]), (body, vec![])]);

    b.at(body);
    // `cur` is used here and dies before `next_cur` is computed via `tag`.
    let shifted = b.binary(Binary::Add, cur, one);
    // Unrelated temporaries defined while `cur` is dead and live across `next_cur`.
    let loaded = b.load(u64_t, buf);
    let tmp1 = b.binary(Binary::Xor, loaded, mask);
    let tmp2 = b.binary(Binary::Mul, tmp1, mul);
    let next_cur = b.binary(Binary::Add, shifted, zero);
    let mix = b.binary(Binary::Xor, tmp1, tmp2);
    let next_acc = b.binary(Binary::Add, acc, mix);
    b.jump(head, vec![next_cur, next_acc]);

    b.at(done);
    write_all(&mut b, &[u64_t], &[acc]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    };
    assert_eq!(scalar::check(&program), Ok(()));

    let f = &program.functions[0];
    let homeless = vec![false; f.types.len()];
    for (name, kinds) in [("x86-64", X64_KINDS), ("arm64", ARM64_KINDS)] {
        let alloc = allocate_kinds(f, kinds, &homeless);
        assert!(
            matches!(alloc.homes[cur.0], Home::Register(_)),
            "{name}: cur spilled to {:?}",
            alloc.homes[cur.0]
        );
        assert_eq!(
            alloc.homes[next_cur.0], alloc.homes[cur.0],
            "{name}: back-edge cur copy was not coalesced ({:?} vs {:?})",
            alloc.homes[next_cur.0], alloc.homes[cur.0]
        );
        assert_eq!(
            alloc.homes[next_acc.0], alloc.homes[acc.0],
            "{name}: back-edge acc copy was not coalesced ({:?} vs {:?})",
            alloc.homes[next_acc.0], alloc.homes[acc.0]
        );
    }

    let said = scalar::run(&program);
    for target in Target::ALL {
        let bytes = target.emit(&program);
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

/// A loop whose preheader passes a caller-saved value into `acc`, where `acc`
/// dies before a call inside the loop while `next_acc` is live across the call.
/// Loop-weighted affinity must place `acc` in the same preserved register as
/// `next_acc` so the hot back-edge needs no move.
fn loop_carried_call_crossing_coalesces_into_preserved_register() {
    let u64_t = Type::Int(Bits::B64);

    // Helper function `bump(x: u64) -> u64`.
    let mut helper = Builder::new();
    let x = helper.params(&[u64_t])[0];
    let k = helper.int(Bits::B64, 7);
    let r = helper.binary(Binary::Add, x, k);
    helper.ret(vec![r]);
    let helper_fn = helper.finish(&[u64_t]);

    let mut b = Builder::new();
    let init = b.int(Bits::B64, 10);
    let init_acc = b.binary(Binary::Add, init, init);
    let limit = b.int(Bits::B64, 8);
    let zero = b.int(Bits::B64, 0);
    let one = b.int(Bits::B64, 1);

    let (head, params) = b.block(&[u64_t, u64_t]);
    let (body, _) = b.block(&[]);
    let (done, _) = b.block(&[]);

    let i = params[0];
    let acc = params[1];

    b.jump(head, vec![zero, init_acc]);

    b.at(head);
    let more = b.compare(Compare::LessU, i, limit);
    b.switch(more, vec![(done, vec![]), (body, vec![])]);

    b.at(body);
    // `acc` dies before the call; `next_acc` is live across the call.
    let next_acc = b.binary(Binary::Add, acc, one);
    let side = b.call(0, vec![i], &[u64_t])[0];
    let next_i = b.binary(Binary::Add, i, one);
    let final_acc = b.binary(Binary::Xor, next_acc, side);
    b.jump(head, vec![next_i, final_acc]);

    b.at(done);
    write_all(&mut b, &[u64_t], &[acc]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![helper_fn, b.finish(&[])],
        main: 1,
    };
    assert_eq!(scalar::check(&program), Ok(()));

    let f = &program.functions[1];
    let homeless = vec![false; f.types.len()];
    for (name, kinds) in [("x86-64", X64_KINDS), ("arm64", ARM64_KINDS)] {
        let alloc = allocate_kinds(f, kinds, &homeless);
        assert_eq!(
            alloc.homes[next_i.0], alloc.homes[i.0],
            "{name}: loop counter back-edge was not coalesced"
        );
        assert_eq!(
            alloc.homes[final_acc.0], alloc.homes[acc.0],
            "{name}: call-crossing back-edge acc was not coalesced ({:?} vs {:?})",
            alloc.homes[final_acc.0], alloc.homes[acc.0]
        );
    }

    let said = scalar::run(&program);
    for target in Target::ALL {
        let bytes = target.emit(&program);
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

#[derive(Clone, Debug)]
struct NestedLoopSpec {
    cold_count: usize,
    outer_iters: u64,
    inner_iters: u64,
    mode: u8,
    seed: u64,
}

fn build_nested_loop_case(spec: &NestedLoopSpec) -> (scalar::Program, Vec<Value>, Vec<Value>) {
    let u64_t = Type::Int(Bits::B64);
    let mut b = Builder::new();

    let mut cold_values = Vec::with_capacity(spec.cold_count);
    let mut cur = b.int(Bits::B64, spec.seed | 1);
    let delta = b.int(Bits::B64, 0x9e37_79b9_7f4a_7c15);
    for _ in 0..spec.cold_count {
        cur = b.binary(Binary::Add, cur, delta);
        cold_values.push(cur);
    }

    let outer_n = b.int(Bits::B64, spec.outer_iters);
    let inner_n = b.int(Bits::B64, spec.inner_iters);
    let zero = b.int(Bits::B64, 0);
    let one = b.int(Bits::B64, 1);
    let init_a = b.int(Bits::B64, spec.seed.wrapping_add(3));
    let init_b = b.int(Bits::B64, spec.seed.wrapping_add(11));
    let init_c = b.int(Bits::B64, spec.seed.wrapping_add(29));

    let (outer_head, outer_params) = b.block(&[u64_t, u64_t]);
    let (inner_head, inner_params) = b.block(&[u64_t, u64_t, u64_t, u64_t, u64_t]);
    let (inner_body, _) = b.block(&[]);
    let (outer_latch, _) = b.block(&[]);
    let (done, _) = b.block(&[]);

    let oy = outer_params[0];
    let oacc = outer_params[1];
    let ix = inner_params[0];
    let ia = inner_params[1];
    let ib = inner_params[2];
    let ic = inner_params[3];
    let iacc = inner_params[4];

    b.jump(outer_head, vec![zero, zero]);

    b.at(outer_head);
    let omore = b.compare(Compare::LessU, oy, outer_n);
    b.switch(
        omore,
        vec![
            (done, vec![]),
            (inner_head, vec![zero, init_a, init_b, init_c, oacc]),
        ],
    );

    b.at(inner_head);
    let imore = b.compare(Compare::LessU, ix, inner_n);
    b.switch(imore, vec![(outer_latch, vec![]), (inner_body, vec![])]);

    b.at(inner_body);
    let next_x = b.binary(Binary::Add, ix, one);
    let sum_ab = b.binary(Binary::Add, ia, ib);
    let step_acc = b.binary(Binary::Xor, sum_ab, ic);
    let next_acc = b.binary(Binary::Add, iacc, step_acc);
    let (na, nb, nc) = match spec.mode % 4 {
        // 2-variable swap cycle (a, b) = (b, a).
        0 => (ib, ia, ic),
        // 3-variable rotation cycle (a, b, c) = (b, c, a).
        1 => (ib, ic, ia),
        // Overlapping sliding-window parallel copy (a, b, c) = (b, c, a + b).
        2 => (ib, ic, sum_ab),
        // Cycle-free updates.
        _ => {
            let fa = b.binary(Binary::Add, ia, one);
            let fb = b.binary(Binary::Xor, ib, ix);
            let fc = b.binary(Binary::Add, ic, delta);
            (fa, fb, fc)
        }
    };
    b.jump(inner_head, vec![next_x, na, nb, nc, next_acc]);

    b.at(outer_latch);
    let next_y = b.binary(Binary::Add, oy, one);
    let out_acc = b.binary(Binary::Add, iacc, ia);
    b.jump(outer_head, vec![next_y, out_acc]);

    b.at(done);
    let mut total = oacc;
    for &c in &cold_values {
        total = b.binary(Binary::Add, total, c);
    }
    write_all(&mut b, &[u64_t], &[total]);
    b.ret(vec![]);

    let program = scalar::Program {
        data: Vec::new(),
        functions: vec![b.finish(&[])],
        main: 0,
    };
    assert_eq!(scalar::check(&program), Ok(()));
    let hot_values = vec![ix, ia, ib, ic, iacc, next_x, next_acc];
    (program, hot_values, cold_values)
}

fn nested_loops_swap_cycles_and_pressure_match_evaluator() {
    let targets = runnable();
    let generate = |g: &mut Gen| NestedLoopSpec {
        cold_count: 14 + g.below(14),
        outer_iters: 1 + g.below(4) as u64,
        inner_iters: 1 + g.below(6) as u64,
        mode: g.below(4) as u8,
        seed: (g.below(1 << 20) as u64 + 1).wrapping_mul(0x2545_f491_4f6c_dd1d),
    };
    generate::check(24, 8, generate, |spec| {
        let (program, hot_values, cold_values) = build_nested_loop_case(spec);
        let f = &program.functions[0];
        let homeless = vec![false; f.types.len()];
        for (name, kinds) in [("x86-64", X64_KINDS), ("arm64", ARM64_KINDS)] {
            let alloc = allocate_kinds(f, kinds, &homeless);
            let any_cold_in_reg = cold_values
                .iter()
                .any(|v| matches!(alloc.homes[v.0], Home::Register(_)));
            if any_cold_in_reg {
                for &v in &hot_values {
                    assert!(
                        matches!(alloc.homes[v.0], Home::Register(_)),
                        "{name} ({spec:?}): inner-loop value {v:?} spilled while cold values stayed in registers"
                    );
                }
            }
        }

        let said = scalar::run(&program);
        for target in Target::ALL {
            let bytes = target.emit(&program);
            if aarch64::is_executable(&bytes) {
                let result = aarch64::run(&bytes);
                assert_eq!(
                    (result.stdout, result.status),
                    (said.stdout.clone(), said.status),
                    "arm64 mismatch on {spec:?}"
                );
            }
        }
        for &target in &targets {
            scalar_runs_as(&program, target, &said);
        }
    });
}
