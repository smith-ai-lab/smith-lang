//! Loop-invariant code motion (`scalar::hoist`): pure loop-invariant
//! instructions move before the loop header, effectful/trapping/written-memory
//! instructions stay inside the loop, and every generated loop program keeps
//! its exact output and side effects.

use std::collections::HashSet;

use smith::lower;
use smith::scalar::{
    self, Binary, Bits, Builder, Compare, Constant, Function, Op, Program, Stream, System, Type,
};

use crate::Test;
use crate::generate;

pub const ONCE: &[Test] = &[
    (
        "nested_loop_hoists_invariant_expressions_before_inner_header",
        nested_loop_hoists_invariant_expressions_before_inner_header,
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
    assert!(
        count_in(f_after, &outer_after, is_mul) >= 1,
        "r * stride should be hoisted into the outer loop before the inner header"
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
    assert_eq!(count_in(f_multi, &inner_m, is_mul), 0);
    assert!(count_in(f_multi, &outer_m, is_mul) >= 1);
    assert_eq!(count_in(f_multi, &inner_m, is_sub), 0);
    assert_eq!(count_in(f_multi, &outer_m, is_sub), 0);
    assert!(count_all(f_multi, is_sub) >= 1);
}

/// Builds a scalar program whose `main` allocates one 8-byte slot initialized to
/// `init`, runs a loop `0..trips` whose body is built by `make_body`, and
/// returns cleanly (printing any output emitted by `make_body`).
fn loop_program(
    trips: u64,
    make_body: impl FnOnce(&mut Builder, smith::scalar::Value, smith::scalar::Value, smith::scalar::Value),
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
            let before = scalar::common(scalar::fold(scalar::thread(scalar::trim(scalar::inline(
                lowered.clone(),
            )))));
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
