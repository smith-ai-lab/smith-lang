//! Loop-invariant code motion (`scalar::hoist`): pure loop-invariant
//! instructions move before the loop header, effectful/trapping/written-memory
//! instructions stay inside the loop, and every generated loop program keeps
//! its exact output and side effects.

use std::collections::HashSet;

use smith::lower;
use smith::scalar::{
    self, Binary, Bits, Builder, Compare, Constant, Function, Op, Program, Stream, System, Type,
};
use smith::target::is_structured;

use crate::generate;
use crate::targets::{runnable, scalar_runs_as};
use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "nested_loop_hoists_invariant_expressions_before_inner_header",
        nested_loop_hoists_invariant_expressions_before_inner_header,
    ),
    (
        "nested_grid_loop_hoists_row_loads_and_strength_reduces_induction_variables",
        nested_grid_loop_hoists_row_loads_and_strength_reduces_induction_variables,
    ),
    (
        "effectful_trapping_and_written_memory_instructions_are_never_hoisted",
        effectful_trapping_and_written_memory_instructions_are_never_hoisted,
    ),
    (
        "hoisting_preserves_generated_loop_programs",
        hoisting_preserves_generated_loop_programs,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "strength_reduction_preserves_wrapping_and_overflow_across_all_widths",
        strength_reduction_preserves_wrapping_and_overflow_across_all_widths,
    ),
    (
        "generated_loops_with_aliasing_mutations_and_calls_match_evaluator_on_all_targets",
        generated_loops_with_aliasing_mutations_and_calls_match_evaluator_on_all_targets,
    ),
];

/// Returns `(header, body_blocks)` for every natural loop in `f`.
fn natural_loops(f: &Function) -> Vec<(usize, HashSet<usize>)> {
    let n = f.blocks.len();
    let mut preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        for j in block.end.jumps() {
            if !preds[j.block].contains(&b) {
                preds[j.block].push(b);
            }
        }
    }
    // Reachability from block 0.
    let mut reach = vec![false; n];
    let mut stack = vec![0usize];
    reach[0] = true;
    while let Some(b) = stack.pop() {
        for j in f.blocks[b].end.jumps() {
            if !reach[j.block] {
                reach[j.block] = true;
                stack.push(j.block);
            }
        }
    }
    // Simple dominator sets: `dom[b]` is the set of blocks dominating `b`.
    let all: HashSet<usize> = (0..n).filter(|&b| reach[b]).collect();
    let mut dom: Vec<HashSet<usize>> = vec![all; n];
    dom[0] = HashSet::from([0]);
    let mut changed = true;
    while changed {
        changed = false;
        for b in 1..n {
            if !reach[b] {
                continue;
            }
            let mut next: Option<HashSet<usize>> = None;
            for &p in &preds[b] {
                if !reach[p] {
                    continue;
                }
                next = Some(match next {
                    None => dom[p].clone(),
                    Some(acc) => acc.intersection(&dom[p]).copied().collect(),
                });
            }
            let mut set = next.unwrap_or_default();
            set.insert(b);
            if set != dom[b] {
                dom[b] = set;
                changed = true;
            }
        }
    }
    // Group backedges by header.
    let mut by_header: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        if !reach[b] {
            continue;
        }
        for j in block.end.jumps() {
            if j.block != 0 && dom[b].contains(&j.block) {
                by_header[j.block].push(b);
            }
        }
    }
    let mut result = Vec::new();
    for (h, latches) in by_header.into_iter().enumerate() {
        if latches.is_empty() {
            continue;
        }
        let mut body = HashSet::from([h]);
        let mut work = Vec::new();
        for latch in latches {
            if body.insert(latch) {
                work.push(latch);
            }
        }
        while let Some(cur) = work.pop() {
            for &p in &preds[cur] {
                if reach[p] && body.insert(p) {
                    work.push(p);
                }
            }
        }
        result.push((h, body));
    }
    result
}

/// Counts instructions matching `pred` inside `blocks`.
fn count_in(f: &Function, blocks: &HashSet<usize>, pred: impl Fn(&Op) -> bool) -> usize {
    blocks
        .iter()
        .flat_map(|&b| &f.blocks[b].instructions)
        .filter(|inst| pred(&inst.op))
        .count()
}

/// Counts instructions matching `pred` in the entire function.
fn count_all(f: &Function, pred: impl Fn(&Op) -> bool) -> usize {
    f.blocks
        .iter()
        .flat_map(|b| &b.instructions)
        .filter(|inst| pred(&inst.op))
        .count()
}

fn nested_loop_hoists_invariant_expressions_before_inner_header() {
    // 1. Real Smith source with a nested loop computing outer-loop-invariant
    //    `row_offset = r * stride` and `limit = w - c` inside the inner loop.
    let source = r#"
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul, wrapping_sub)

fn main() <Console, Alloc> {
  cols: u64 = 5
  stride: u64 = 10
  mut acc: u64 = 0
  loop r in 0..4 {
    loop k in 0..cols {
      row_offset = wrapping_mul(r, stride)
      limit = wrapping_sub(cols, r)
      acc = wrapping_add(acc, wrapping_add(row_offset, wrapping_add(limit, k)))
    }
  }
  print("{acc}")
}
"#;
    let lowered = lower(source.as_bytes()).expect("nested loop program lowers");
    let before = scalar::common(scalar::fold(scalar::thread(scalar::trim(scalar::inline(
        lowered.clone(),
    )))));
    let after = scalar::hoist(before.clone());
    assert_eq!(scalar::check(&after), Ok(()));
    assert_eq!(scalar::run(&after), scalar::run(&before));

    // Find the nested loops in `main` (two natural loops, one nested in
    // the other).
    let find_nested = |p: &Program| -> (usize, HashSet<usize>, HashSet<usize>) {
        let idx = p.main;
        let f = &p.functions[idx];
        let loops = natural_loops(f);
        for (h_in, b_in) in &loops {
            for (h_out, b_out) in &loops {
                if h_in != h_out && b_in.is_subset(b_out) {
                    return (idx, b_out.clone(), b_in.clone());
                }
            }
        }
        panic!("expected a nested loop in main");
    };

    let (fn_idx, _, inner_before) = find_nested(&before);
    let is_mul = |op: &Op| {
        matches!(
            op,
            Op::Binary {
                op: Binary::Mul,
                ..
            }
        )
    };
    let is_sub = |op: &Op| {
        matches!(
            op,
            Op::Binary {
                op: Binary::Sub,
                ..
            }
        )
    };
    assert!(
        count_in(&before.functions[fn_idx], &inner_before, is_mul) >= 1,
        "mul should start inside the inner loop before hoisting"
    );
    assert!(
        count_in(&before.functions[fn_idx], &inner_before, is_sub) >= 1,
        "sub should start inside the inner loop before hoisting"
    );

    let (fn_idx_after, outer_after, inner_after) = find_nested(&after);
    let f_after = &after.functions[fn_idx_after];
    assert_eq!(
        count_in(f_after, &inner_after, is_mul),
        0,
        "inner loop must no longer contain outer-invariant mul after hoisting"
    );
    assert_eq!(
        count_in(f_after, &inner_after, is_sub),
        0,
        "inner loop must no longer contain outer-invariant sub after hoisting"
    );
    assert_eq!(
        count_in(f_after, &outer_after, is_mul),
        0,
        "r * stride should be hoisted out of the inner loop and strength-reduced in the outer loop"
    );
    assert!(
        count_in(f_after, &outer_after, is_sub) >= 1,
        "cols - r should be hoisted into the outer loop before the inner header"
    );

    // 2. Multi-level hoisting: an instruction invariant in both inner and outer
    //    loops (e.g. `w - c` on parameters) is hoisted out of both loops.
    let int = Type::Int(Bits::B64);
    let mut b = Builder::new();
    let ps = b.params(&[int, int, int, int]);
    let (rows, w, stride, c) = (ps[0], ps[1], ps[2], ps[3]);
    let zero = b.int(Bits::B64, 0);
    let one = b.int(Bits::B64, 1);

    let (outer_h, outer_p) = b.block(&[int, int]);
    let (inner_h, inner_p) = b.block(&[int, int]);
    let (inner_body, _) = b.block(&[]);
    let (outer_latch, outer_latch_p) = b.block(&[int]);
    let (done, done_p) = b.block(&[int]);

    b.jump(outer_h, vec![zero, zero]);

    b.at(outer_h);
    let r = outer_p[0];
    let outer_acc = outer_p[1];
    let r_cond = b.compare(Compare::LessU, r, rows);
    b.switch(
        r_cond,
        vec![(done, vec![outer_acc]), (inner_h, vec![zero, outer_acc])],
    );

    b.at(inner_h);
    let k = inner_p[0];
    let inner_acc = inner_p[1];
    let k_cond = b.compare(Compare::LessU, k, w);
    b.switch(
        k_cond,
        vec![(outer_latch, vec![inner_acc]), (inner_body, vec![])],
    );

    b.at(inner_body);
    let row_off = b.binary(Binary::Mul, r, stride);
    let limit = b.binary(Binary::Sub, w, c);
    let sum1 = b.binary(Binary::Add, row_off, limit);
    let sum2 = b.binary(Binary::Add, sum1, k);
    let next_acc = b.binary(Binary::Add, inner_acc, sum2);
    let next_k = b.binary(Binary::Add, k, one);
    b.jump(inner_h, vec![next_k, next_acc]);

    b.at(outer_latch);
    let latch_acc = outer_latch_p[0];
    let next_r = b.binary(Binary::Add, r, one);
    b.jump(outer_h, vec![next_r, latch_acc]);

    b.at(done);
    let res = done_p[0];
    b.ret(vec![res]);
    let helper = b.finish(&[int]);

    let mut m = Builder::new();
    let a_rows = m.int(Bits::B64, 4);
    let a_w = m.int(Bits::B64, 5);
    let a_stride = m.int(Bits::B64, 10);
    let a_c = m.int(Bits::B64, 2);
    let total = m.call(1, vec![a_rows, a_w, a_stride, a_c], &[int])[0];
    let byte = m.narrow(total, Bits::B8);
    let m_one = m.int(Bits::B64, 1);
    let buf = m.allocate(m_one);
    m.store(buf, byte);
    m.emit(
        Op::System {
            call: System::Write(Stream::Stdout),
            args: vec![buf, m_one],
        },
        &[],
    );
    m.ret(vec![]);

    let multi_before = Program {
        data: vec![],
        functions: vec![m.finish(&[]), helper],
        main: 0,
    };
    assert_eq!(scalar::check(&multi_before), Ok(()));
    let multi_after = scalar::hoist(multi_before.clone());
    assert_eq!(scalar::check(&multi_after), Ok(()));
    assert_eq!(scalar::run(&multi_after), scalar::run(&multi_before));

    let f_multi = &multi_after.functions[1];
    let loops = natural_loops(f_multi);
    let (outer_m, inner_m) = loops
        .iter()
        .find_map(|(h_in, b_in)| {
            loops.iter().find_map(|(h_out, b_out)| {
                (h_in != h_out && b_in.is_subset(b_out)).then(|| (b_out.clone(), b_in.clone()))
            })
        })
        .expect("expected nested loop in helper");
    let multi_removed = scalar::remove(multi_after.clone());
    assert_eq!(scalar::check(&multi_removed), Ok(()));
    assert_eq!(scalar::run(&multi_removed), scalar::run(&multi_before));
    assert_eq!(count_all(&multi_removed.functions[1], is_mul), 0);
    assert_eq!(count_in(f_multi, &inner_m, is_mul), 0);
    assert_eq!(count_in(f_multi, &inner_m, is_sub), 0);
    assert_eq!(count_in(f_multi, &outer_m, is_sub), 0);
    assert!(count_all(f_multi, is_sub) >= 1);
}

/// Builds a scalar program whose `main` allocates one 8-byte slot initialized to
/// `init`, runs a loop `0..trips` whose body is built by `make_body`, and
/// returns cleanly (printing any output emitted by `make_body`).
fn loop_program(
    trips: u64,
    make_body: impl FnOnce(
        &mut Builder,
        smith::scalar::Value,
        smith::scalar::Value,
        smith::scalar::Value,
    ),
) -> Program {
    let int = Type::Int(Bits::B64);
    let mut m = Builder::new();
    let eight = m.int(Bits::B64, 8);
    let slot = m.allocate(eight);
    let init = m.int(Bits::B64, 7);
    m.store(slot, init);
    let limit = m.int(Bits::B64, trips);
    let zero = m.int(Bits::B64, 0);
    let one = m.int(Bits::B64, 1);

    let (header, h_params) = m.block(&[int]);
    let (body, _) = m.block(&[]);
    let (done, _) = m.block(&[]);

    m.jump(header, vec![zero]);

    m.at(header);
    let i = h_params[0];
    let cond = m.compare(Compare::LessU, i, limit);
    m.switch(cond, vec![(done, vec![]), (body, vec![])]);

    m.at(body);
    make_body(&mut m, i, slot, zero);
    let next = m.binary(Binary::Add, i, one);
    m.jump(header, vec![next]);

    m.at(done);
    let final_val = m.load(int, slot);
    let text = m.emit(Op::Constant(Constant::Data(0)), &[Type::Address])[0];
    let byte = m.narrow(final_val, Bits::B8);
    // Write `final_val` as a single byte into a freshly allocated buffer and
    // print it so memory state is observable in stdout.
    let buf = m.allocate(one);
    m.store(buf, byte);
    m.emit(
        Op::System {
            call: System::Write(Stream::Stdout),
            args: vec![buf, one],
        },
        &[],
    );
    let _ = text;
    m.ret(vec![]);

    Program {
        data: vec![b"X".to_vec().into()],
        functions: vec![m.finish(&[])],
        main: 0,
    }
}

fn effectful_trapping_and_written_memory_instructions_are_never_hoisted() {
    let int = Type::Int(Bits::B64);

    // 1. Trapping division with invariant divisor 0 inside a 0-trip loop must
    //    NEVER be hoisted (hoisting would trap).
    for div_op in [Binary::DivU, Binary::DivS, Binary::RemU, Binary::RemS] {
        let before = loop_program(0, |m, _, slot, zero| {
            let ten = m.int(Bits::B64, 10);
            let q = m.binary(div_op, ten, zero);
            m.store(slot, q);
        });
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(loops.len(), 1);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::Binary { op: b, .. } if *b == div_op
            )),
            1,
            "{div_op:?} must stay inside the loop"
        );
    }

    // 2. Effectful System::Write with invariant operands must NEVER be hoisted.
    {
        let before = loop_program(3, |m, _, _, _| {
            let text = m.emit(Op::Constant(Constant::Data(0)), &[Type::Address])[0];
            let one = m.int(Bits::B64, 1);
            m.emit(
                Op::System {
                    call: System::Write(Stream::Stdout),
                    args: vec![text, one],
                },
                &[],
            );
        });
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::System {
                    call: System::Write(Stream::Stdout),
                    ..
                }
            )),
            1,
            "System::Write must stay inside the loop"
        );
    }

    // 3. Op::Store with invariant operands in a 0-trip loop must NEVER be hoisted.
    {
        let before = loop_program(0, |m, _, slot, _| {
            let forty_two = m.int(Bits::B64, 42);
            m.store(slot, forty_two);
        });
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::Store { .. }
            )),
            1,
            "Op::Store must stay inside the loop"
        );
    }

    // 4. Op::Call with invariant operands must NEVER be hoisted.
    {
        let mut callee = Builder::new();
        let x = callee.params(&[int])[0];
        let one = callee.int(Bits::B64, 1);
        let y = callee.binary(Binary::Add, x, one);
        callee.ret(vec![y]);
        let callee_fn = callee.finish(&[int]);

        let mut before = loop_program(3, |m, _, slot, zero| {
            let r = m.call(1, vec![zero], &[int])[0];
            m.store(slot, r);
        });
        before.functions.push(callee_fn);
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::Call { .. }
            )),
            1,
            "Op::Call must stay inside the loop"
        );
    }

    // 5. Op::Load from memory written inside the loop must NEVER be hoisted.
    {
        let mut m = Builder::new();
        let eight = m.int(Bits::B64, 8);
        let slot = m.allocate(eight);
        let init = m.int(Bits::B64, 10);
        m.store(slot, init);
        let zero = m.int(Bits::B64, 0);
        let one = m.int(Bits::B64, 1);
        let three = m.int(Bits::B64, 3);

        let (header, h_params) = m.block(&[int, int]);
        let (body, _) = m.block(&[]);
        let (done, _) = m.block(&[]);

        m.jump(header, vec![zero, zero]);

        m.at(header);
        let i = h_params[0];
        let acc = h_params[1];
        // Load in header, while body stores to `slot`!
        let cur = m.load(int, slot);
        let cond = m.compare(Compare::LessU, i, three);
        m.switch(cond, vec![(done, vec![]), (body, vec![])]);

        m.at(body);
        let next_val = m.binary(Binary::Add, cur, one);
        m.store(slot, next_val);
        let next_acc = m.binary(Binary::Add, acc, cur);
        let next_i = m.binary(Binary::Add, i, one);
        m.jump(header, vec![next_i, next_acc]);

        m.at(done);
        let byte = m.narrow(acc, Bits::B8);
        let buf = m.allocate(one);
        m.store(buf, byte);
        m.emit(
            Op::System {
                call: System::Write(Stream::Stdout),
                args: vec![buf, one],
            },
            &[],
        );
        m.ret(vec![]);

        let before = Program {
            data: vec![],
            functions: vec![m.finish(&[])],
            main: 0,
        };
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::Load { .. }
            )),
            1,
            "Load in loop that writes memory must not be hoisted"
        );
    }

    // 6. Op::Load in loop header with NO writes/calls/syscalls IS hoisted.
    {
        let mut m = Builder::new();
        let eight = m.int(Bits::B64, 8);
        let slot = m.allocate(eight);
        let init = m.int(Bits::B64, 11);
        m.store(slot, init);
        let zero = m.int(Bits::B64, 0);
        let one = m.int(Bits::B64, 1);
        let four = m.int(Bits::B64, 4);

        let (header, h_params) = m.block(&[int, int]);
        let (body, _) = m.block(&[]);
        let (done, _) = m.block(&[]);

        m.jump(header, vec![zero, zero]);

        m.at(header);
        let i = h_params[0];
        let acc = h_params[1];
        let val = m.load(int, slot);
        let cond = m.compare(Compare::LessU, i, four);
        m.switch(cond, vec![(done, vec![]), (body, vec![])]);

        m.at(body);
        let next_acc = m.binary(Binary::Add, acc, val);
        let next_i = m.binary(Binary::Add, i, one);
        m.jump(header, vec![next_i, next_acc]);

        m.at(done);
        let byte = m.narrow(acc, Bits::B8);
        let buf = m.allocate(one);
        m.store(buf, byte);
        m.emit(
            Op::System {
                call: System::Write(Stream::Stdout),
                args: vec![buf, one],
            },
            &[],
        );
        m.ret(vec![]);

        let before = Program {
            data: vec![],
            functions: vec![m.finish(&[])],
            main: 0,
        };
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::Load { .. }
            )),
            0,
            "Header Load in read-only loop should be hoisted before the header"
        );
    }

    // 7. Op::Load in a non-header block of a read-only 0-trip loop with a null
    //    address must NEVER be hoisted (would fault if hoisted).
    {
        let mut m = Builder::new();
        let null = m.emit(Op::Constant(Constant::Null), &[Type::Address])[0];
        let zero = m.int(Bits::B64, 0);
        let one = m.int(Bits::B64, 1);

        let (header, h_params) = m.block(&[int, int]);
        let (body, _) = m.block(&[]);
        let (done, _) = m.block(&[]);

        m.jump(header, vec![zero, zero]);

        m.at(header);
        let i = h_params[0];
        let acc = h_params[1];
        let cond = m.compare(Compare::LessU, i, zero);
        m.switch(cond, vec![(done, vec![]), (body, vec![])]);

        m.at(body);
        let loaded = m.load(int, null);
        let next_acc = m.binary(Binary::Add, acc, loaded);
        let next_i = m.binary(Binary::Add, i, one);
        m.jump(header, vec![next_i, next_acc]);

        m.at(done);
        m.ret(vec![]);

        let before = Program {
            data: vec![],
            functions: vec![m.finish(&[])],
            main: 0,
        };
        assert_eq!(scalar::check(&before), Ok(()));
        let after = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&after), Ok(()));
        assert_eq!(scalar::run(&after), scalar::run(&before));
        let loops = natural_loops(&after.functions[0]);
        assert_eq!(
            count_in(&after.functions[0], &loops[0].1, |op| matches!(
                op,
                Op::Load { .. }
            )),
            1,
            "Conditional Load inside 0-trip loop must not be hoisted"
        );
    }
}

fn hoisting_preserves_generated_loop_programs() {
    generate::check(
        0x4C49_434D,
        24,
        |g| {
            let outer_n = g.below(5);
            let inner_n = g.below(5);
            let break_outer = g.below(6);
            let break_inner = g.below(6);
            let stride = 1 + g.below(17);
            let delta = g.below(9);
            let print_inside = g.one_in(2);

            let print_stmt = if print_inside {
                "print(\"{row_off},{adj}\")"
            } else {
                ""
            };
            format!(
                "use std.console (Console, print)\n\
                 use std.int (wrapping_add, wrapping_mul, wrapping_sub)\n\
                 \n\
                 fn main() <Console, Alloc> {{\n\
                   mut total: u64 = 0\n\
                   stride: u64 = {stride}\n\
                   delta: u64 = {delta}\n\
                   loop r in 0..{outer_n} {{\n\
                     if r == {break_outer} {{ break }}\n\
                     loop c in 0..{inner_n} {{\n\
                       if c == {break_inner} {{ break }}\n\
                       row_off = wrapping_mul(r, stride)\n\
                       adj = wrapping_sub(stride, delta)\n\
                       {print_stmt}\n\
                       total = wrapping_add(total, wrapping_add(row_off, wrapping_add(adj, c)))\n\
                     }}\n\
                   }}\n\
                   print(\"{{total}}\")\n\
                 }}\n"
            )
        },
        |source| {
            let lowered = lower(source.as_bytes()).expect("generated loop program lowers");
            let before = scalar::common(scalar::fold(scalar::thread(scalar::trim(
                scalar::inline(lowered.clone()),
            ))));
            let after = scalar::hoist(before.clone());
            assert_eq!(scalar::check(&after), Ok(()), "malformed:\n{source}");
            assert_eq!(
                scalar::run(&after),
                scalar::run(&before),
                "LICM changed behavior:\n{source}"
            );
            let full = scalar::passes(&lowered);
            assert_eq!(scalar::check(&full), Ok(()), "malformed passes:\n{source}");
            assert_eq!(
                scalar::run(&full),
                scalar::run(&lowered),
                "full passes changed behavior:\n{source}"
            );
        },
    );
}

fn nested_grid_loop_hoists_row_loads_and_strength_reduces_induction_variables() {
    // 1. Nested grid loop: `row = grid[r]` pointer/length loads must be hoisted
    //    outside the inner loop after rotation, and `c2 = c + (r2 - r)` must be
    //    strength-reduced to a single increment (no `Sub` in the inner loop).
    let grid_source = r#"
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul, wrapping_sub)
use std.list (push)

fn scan_grid(grid: List[List[u8]], c: u64) -> u64 {
  h = grid.size
  mut acc: u64 = 0
  loop r in 0..h {
    loop r2 in r + 1..h {
      s = wrapping_sub(r2, r)
      c2 = wrapping_add(c, s)
      row = grid[r]
      if c2 < row.size {
        acc = wrapping_add(acc, row[c2])
      }
    }
  }
  acc
}

fn sink(v: u64) <Console, Alloc> {
  print("{v}")
}

fn sum_strided(xs: List[u8], base: u64, stride: u64, n: u64) -> u64 <Console, Alloc> {
  mut acc: u64 = 0
  loop i in 0..n {
    idx = wrapping_add(base, wrapping_mul(i, stride))
    if idx < xs.size {
      acc = wrapping_add(acc, xs[idx])
    }
  }
  sink(acc)
  acc
}

fn main() <Console, Alloc> {
  mut grid: List[List[u8]] = []
  loop r in 0..6 {
    mut row: List[u8] = []
    loop col in 0..8 {
      push(mut row, r + col)
    }
    push(mut grid, take row)
  }
  a = scan_grid(grid, 1)
  b = scan_grid(grid, 2)
  mut flat: List[u8] = []
  loop i in 0..40 {
    push(mut flat, i)
  }
  s1 = sum_strided(flat, 2, 3, 10)
  s2 = sum_strided(flat, 1, 4, 8)
  print("{a},{b},{s1},{s2}")
}
"#;
    let lowered = lower(grid_source.as_bytes()).expect("grid program lowers");
    let full = scalar::passes(&lowered);
    assert_eq!(scalar::check(&full), Ok(()));
    for f in &full.functions {
        assert!(
            is_structured(f),
            "function `{}` lost structured control flow",
            f.name
        );
    }
    assert_eq!(scalar::run(&full), scalar::run(&lowered));

    // Inspect `scan_grid`: find the inner loop of the nested loop.
    let scan_fn = full
        .functions
        .iter()
        .find(|f| f.name.ends_with("scan_grid"))
        .expect("scan_grid function present");
    let loops = natural_loops(scan_fn);
    let inner_body = loops
        .iter()
        .find_map(|(h_in, b_in)| {
            loops.iter().find_map(|(h_out, b_out)| {
                (h_in != h_out && b_in.is_subset(b_out)).then(|| b_in.clone())
            })
        })
        .expect("expected nested loop in scan_grid");
    assert_eq!(
        count_in(scan_fn, &inner_body, |op| matches!(
            op,
            Op::Load {
                ty: Type::Address,
                ..
            }
        )),
        0,
        "row pointer Load must be hoisted out of the inner grid loop"
    );
    assert_eq!(
        count_in(scan_fn, &inner_body, |op| matches!(
            op,
            Op::Load {
                ty: Type::Int(Bits::B64),
                ..
            }
        )),
        0,
        "row length Load must be hoisted out of the inner grid loop"
    );
    assert_eq!(
        count_in(scan_fn, &inner_body, |op| matches!(
            op,
            Op::Binary {
                op: Binary::Sub,
                ..
            }
        )),
        0,
        "c + (r2 - r) must be strength-reduced so no Sub remains in the inner loop"
    );

    // Inspect `sum_strided`: `base + i * stride` must have 0 `Mul` in the loop.
    let strided_fn = full
        .functions
        .iter()
        .find(|f| f.name.ends_with("sum_strided"))
        .expect("sum_strided function present");
    let strided_loops = natural_loops(strided_fn);
    assert_eq!(strided_loops.len(), 1);
    assert_eq!(
        count_in(strided_fn, &strided_loops[0].1, |op| matches!(
            op,
            Op::Binary {
                op: Binary::Mul,
                ..
            }
        )),
        0,
        "base + i * stride must be strength-reduced so no Mul remains in the loop"
    );

    // 2. Rotated loop with a `Store` must NOT hoist a `Load` from mutable memory.
    let mut_loop_source = r#"
use std.console (Console, print)
use std.int (wrapping_add)
use std.list (push)

fn sink(v: u64) <Console, Alloc> {
  print("{v}")
}

fn accumulate_mut(xs: mut List[u64], n: u64) -> u64 <Console, Alloc> {
  mut total: u64 = 0
  loop i in 0..n {
    if xs.size > 0 {
      cur = xs[0]
      total = wrapping_add(total, cur)
      xs[0] = wrapping_add(cur, 1)
    }
  }
  sink(total)
  total
}

fn main() <Console, Alloc> {
  mut xs: List[u64] = []
  push(mut xs, 5)
  a = accumulate_mut(mut xs, 4)
  b = accumulate_mut(mut xs, 3)
  print("{a},{b}")
}
"#;
    let mut_lowered = lower(mut_loop_source.as_bytes()).expect("mut loop lowers");
    let mut_full = scalar::passes(&mut_lowered);
    assert_eq!(scalar::check(&mut_full), Ok(()));
    assert_eq!(scalar::run(&mut_full), scalar::run(&mut_lowered));
    let acc_fn = mut_full
        .functions
        .iter()
        .find(|f| f.name.ends_with("accumulate_mut"))
        .expect("accumulate_mut present");
    let acc_loops = natural_loops(acc_fn);
    assert_eq!(acc_loops.len(), 1);
    assert!(
        count_in(acc_fn, &acc_loops[0].1, |op| matches!(op, Op::Load { .. })) >= 1,
        "Load in a loop containing a Store must stay inside the loop even after rotation"
    );
}

fn strength_reduction_preserves_wrapping_and_overflow_across_all_widths() {
    // Test wrapping/overflow edge cases for affine IVs across B8, B16, B32, B64:
    // - `c + (r2 - r)` wrapping across the width boundary
    // - `k - (i + off)` wrapping below 0
    // - `i * stride` where `step * stride == 0 (mod 2^W)` (Delta::Zero)
    // - `i * stride` with odd wrapping stride
    let build_width_program = |bits: Bits, trips: u64, step: u64, r: u64, c: u64, stride: u64| {
        let int = Type::Int(bits);
        let mut b = Builder::new();
        let zero = b.int(bits, 0);
        let lim = b.int(Bits::B64, trips);
        let one64 = b.int(Bits::B64, 1);
        let step_v = b.int(bits, step);
        let r_v = b.int(bits, r);
        let c_v = b.int(bits, c);
        let stride_v = b.int(bits, stride);
        let start_iv = b.int(bits, r.wrapping_add(1));

        let (header, hp) = b.block(&[Type::Int(Bits::B64), int, int]);
        let (body, _) = b.block(&[]);
        let (done, _) = b.block(&[]);

        let zero64 = b.int(Bits::B64, 0);
        b.jump(header, vec![zero64, start_iv, zero]);

        b.at(header);
        let cnt = hp[0];
        let iv = hp[1];
        let acc = hp[2];
        let cond = b.compare(Compare::LessU, cnt, lim);
        b.switch(cond, vec![(done, vec![]), (body, vec![])]);

        b.at(body);
        let s = b.binary(Binary::Sub, iv, r_v);
        let c2 = b.binary(Binary::Add, c_v, s);
        let c3 = b.binary(Binary::Sub, c_v, s);
        let scaled = b.binary(Binary::Mul, iv, stride_v);
        let t1 = b.binary(Binary::Add, c2, c3);
        let t2 = b.binary(Binary::Add, t1, scaled);
        let next_acc = b.binary(Binary::Add, acc, t2);
        let next_cnt = b.binary(Binary::Add, cnt, one64);
        let next_iv = b.binary(Binary::Add, iv, step_v);
        b.jump(header, vec![next_cnt, next_iv, next_acc]);

        b.at(done);
        let out_byte = match bits {
            Bits::B8 => acc,
            _ => b.narrow(acc, Bits::B8),
        };
        let buf = b.allocate(one64);
        b.store(buf, out_byte);
        b.emit(
            Op::System {
                call: System::Write(Stream::Stdout),
                args: vec![buf, one64],
            },
            &[],
        );
        b.ret(vec![]);

        Program {
            data: vec![],
            functions: vec![b.finish(&[])],
            main: 0,
        }
    };

    let cases: &[(Bits, u64, u64, u64, u64, u64)] = &[
        // B8: wraps past 255, and step=4 * stride=64 == 0 mod 256 (Delta::Zero).
        (Bits::B8, 12, 1, 250, 200, 3),
        (Bits::B8, 10, 4, 253, 5, 64),
        (Bits::B8, 9, 255, 2, 10, 7),
        // B16: wraps past 65535.
        (Bits::B16, 12, 5, 65530, 65500, 13),
        // B32: wraps past u32::MAX.
        (
            Bits::B32,
            12,
            7,
            u32::MAX as u64 - 3,
            u32::MAX as u64 - 10,
            19,
        ),
        // B64: wraps past u64::MAX, plus 0-trip case.
        (Bits::B64, 12, 3, u64::MAX - 2, u64::MAX - 5, 29),
        (Bits::B64, 0, 1, u64::MAX, 42, 17),
    ];

    let targets = runnable();
    for &(bits, trips, step, r, c, stride) in cases {
        let before = build_width_program(bits, trips, step, r, c, stride);
        assert_eq!(scalar::check(&before), Ok(()));
        let hoisted = scalar::hoist(before.clone());
        assert_eq!(scalar::check(&hoisted), Ok(()));
        assert_eq!(scalar::run(&hoisted), scalar::run(&before));
        let full = scalar::passes(&before);
        assert_eq!(scalar::check(&full), Ok(()));
        for f in &full.functions {
            assert!(is_structured(f));
        }
        let expected = scalar::run(&before);
        assert_eq!(scalar::run(&full), expected);
        for &target in &targets {
            scalar_runs_as(&full, target, &expected);
        }
    }
}

fn generated_loops_with_aliasing_mutations_and_calls_match_evaluator_on_all_targets() {
    let targets = runnable();
    generate::check(
        0x4C49_5352,
        16,
        |g| {
            let h = 1 + g.below(5);
            let w = 1 + g.below(6);
            let c_start = g.below(4);
            let stride = 1 + g.below(5);
            let mutate_in_loop = g.one_in(2);
            let call_in_loop = g.one_in(2);

            let mut_stmt = if mutate_in_loop {
                "if buf.size > 0 { buf[0] = wrapping_add(buf[0], 1) }"
            } else {
                ""
            };
            let call_stmt = if call_in_loop {
                "acc = wrapping_add(acc, bump(c2, row_v))"
            } else {
                "acc = wrapping_add(acc, wrapping_add(c2, row_v))"
            };

            format!(
                "use std.console (Console, print)\n\
                 use std.int (wrapping_add, wrapping_mul, wrapping_sub)\n\
                 use std.list (push)\n\
                 \n\
                 fn bump(a: u64, b: u64) -> u64 {{\n\
                   wrapping_add(wrapping_add(a, b), 3)\n\
                 }}\n\
                 \n\
                 fn run_case(grid: List[List[u8]], buf: mut List[u64], c: u64, stride: u64) -> u64 {{\n\
                   h = grid.size\n\
                   mut acc: u64 = 0\n\
                   loop r in 0..h {{\n\
                     loop r2 in r + 1..h {{\n\
                       s = wrapping_sub(r2, r)\n\
                       c2 = wrapping_add(c, s)\n\
                       row = grid[r]\n\
                       row_v: u64 = if c2 < row.size {{ row[c2] }} else {{ 0 }}\n\
                       {mut_stmt}\n\
                       {call_stmt}\n\
                       if buf.size > 0 {{\n\
                         acc = wrapping_add(acc, buf[0])\n\
                       }}\n\
                       scaled = wrapping_add(c, wrapping_mul(r2, stride))\n\
                       acc = wrapping_add(acc, scaled)\n\
                     }}\n\
                   }}\n\
                   acc\n\
                 }}\n\
                 \n\
                 fn main() <Console, Alloc> {{\n\
                   mut grid: List[List[u8]] = []\n\
                   loop r in 0..{h} {{\n\
                     mut row: List[u8] = []\n\
                     loop col in 0..{w} {{\n\
                       push(mut row, r + col)\n\
                     }}\n\
                     push(mut grid, take row)\n\
                   }}\n\
                   mut buf: List[u64] = []\n\
                   push(mut buf, 7)\n\
                   ans = run_case(grid, mut buf, {c_start}, {stride})\n\
                   print(\"{{ans}}\")\n\
                 }}\n"
            )
        },
        |source| {
            let lowered = lower(source.as_bytes()).expect("generated program lowers");
            let full = scalar::passes(&lowered);
            assert_eq!(scalar::check(&full), Ok(()), "malformed:\n{source}");
            for f in &full.functions {
                assert!(is_structured(f), "unstructured:\n{source}");
            }
            let expected = scalar::run(&lowered);
            assert_eq!(
                scalar::run(&full),
                expected,
                "passes changed behavior:\n{source}"
            );
            for &target in &targets {
                scalar_runs_as(&full, target, &expected);
            }
        },
    );
}
