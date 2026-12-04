//! The sixth pass over the scalar form: loop-invariant instructions are
//! hoisted out of natural loops to their preheaders.
//!
//! Natural loops are found from backedges whose targets dominate their
//! sources, grouped by header, and processed innermost-first so an
//! instruction hoisted from an inner loop can be hoisted out of enclosing
//! loops as well. Only provably pure, non-trapping instructions (and
//! header-only loads in loops that contain no stores, calls, or system calls)
//! whose operands are all defined outside the loop or themselves hoisted are
//! moved. Division and remainder instructions are never hoisted, as a loop
//! may execute zero times or only guard a division on a condition inside the
//! loop.

use super::common::dominated;
use super::graph::{self, jumps, jumps_mut};
use super::{Binary, Block, End, Function, Instruction, Jump, Op, Program, Value};

/// The program with provably pure, non-trapping loop-invariant instructions
/// hoisted before each natural loop's header.
pub fn hoist(program: Program) -> Program {
    Program {
        data: program.data,
        functions: program.functions.into_iter().map(hoisted).collect(),
        main: program.main,
    }
}

/// Whether `op` is pure and total (cannot trap or perform side effects on any
/// input), so it may be hoisted out of any block in a loop or speculated in an
/// if-converted arm even when the block is conditional.
pub(super) fn safe_pure(op: &Op) -> bool {
    match op {
        Op::Binary {
            op: Binary::DivU | Binary::DivS | Binary::RemU | Binary::RemS,
            ..
        } => false,
        Op::Constant(_)
        | Op::Binary { .. }
        | Op::Compare { .. }
        | Op::Overflows { .. }
        | Op::FloatBinary { .. }
        | Op::FloatFused { .. }
        | Op::VectorFloatFused { .. }
        | Op::FloatNegate(_)
        | Op::FloatSqrt(_)
        | Op::FloatRound { .. }
        | Op::FloatBits(_)
        | Op::FloatFromBits(_)
        | Op::FloatCompare { .. }
        | Op::FloatFromInt { .. }
        | Op::IntFromFloat { .. }
        | Op::FloatResize(_)
        | Op::VectorBinary { .. }
        | Op::VectorFloatBinary { .. }
        | Op::VectorCompare { .. }
        | Op::VectorFloatCompare { .. }
        | Op::VectorChoose { .. }
        | Op::VectorSplat(_)
        | Op::VectorExtract { .. }
        | Op::VectorInsert { .. }
        | Op::VectorSum(_)
        | Op::VectorFirstSet(_)
        | Op::Widen { .. }
        | Op::Narrow(_)
        | Op::Choose { .. } => true,
        Op::Frame { .. }
        | Op::Load { .. }
        | Op::Store { .. }
        | Op::Call { .. }
        | Op::System { .. } => false,
    }
}

/// Whether `op` may trap or have an observable effect, so a `Load` later in
/// the loop header must not be hoisted past it.
fn may_trap(op: &Op) -> bool {
    matches!(
        op,
        Op::Binary {
            op: Binary::DivU | Binary::DivS | Binary::RemU | Binary::RemS,
            ..
        } | Op::Load { .. }
            | Op::Store { .. }
            | Op::Call { .. }
            | Op::System { .. }
    )
}

struct NaturalLoop {
    header: usize,
    body: Vec<usize>,
}

fn hoisted(mut f: Function) -> Function {
    let n = f.blocks.len();
    if n <= 1 {
        return f;
    }
    let order = graph::reverse_postorder(&f);
    let mut rpo_pos = vec![usize::MAX; n];
    for (pos, &b) in order.iter().enumerate() {
        rpo_pos[b] = pos;
    }
    // Fast exit: most functions have no loops at all.
    let has_backedge = order.iter().any(|&b| {
        jumps(&f.blocks[b].end)
            .iter()
            .any(|j| rpo_pos[j.block] <= rpo_pos[b])
    });
    if !has_backedge {
        return f;
    }

    let children = dominated(&f);
    let mut dom_in = vec![0usize; n];
    let mut dom_out = vec![0usize; n];
    let mut dom_depth = vec![0usize; n];
    {
        let mut tick = 0usize;
        let mut stack = vec![(0usize, 0usize)];
        while let Some((b, next)) = stack.last_mut() {
            let b = *b;
            if *next == 0 {
                tick += 1;
                dom_in[b] = tick;
            }
            if let Some(&child) = children[b].get(*next) {
                *next += 1;
                dom_depth[child] = dom_depth[b] + 1;
                stack.push((child, 0));
            } else {
                dom_out[b] = tick;
                stack.pop();
            }
        }
    }
    let dominates = |a: usize, b: usize| {
        dom_in[a] != 0 && dom_in[b] != 0 && dom_in[a] <= dom_in[b] && dom_out[b] <= dom_out[a]
    };

    // Group natural loop backedges by header (skipping block 0, which holds
    // function parameters and has no outside predecessor).
    let mut latches: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut headers: Vec<usize> = Vec::new();
    for &b in &order {
        for j in jumps(&f.blocks[b].end) {
            let h = j.block;
            if h != 0 && dominates(h, b) {
                if latches[h].is_empty() {
                    headers.push(h);
                }
                latches[h].push(b);
            }
        }
    }
    if headers.is_empty() {
        return f;
    }

    // Build deduplicated predecessor lists: reachable predecessors for loop
    // discovery, and all predecessors (including unreachable blocks) so
    // well-formedness is preserved on every block in the function.
    let mut reach_preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut all_preds: Vec<Vec<usize>> = vec![Vec::new(); n];
    for (b, block) in f.blocks.iter().enumerate() {
        let reachable = dom_in[b] != 0;
        for j in jumps(&block.end) {
            let to = j.block;
            if all_preds[to].last() != Some(&b) {
                all_preds[to].push(b);
            }
            if reachable && reach_preds[to].last() != Some(&b) {
                reach_preds[to].push(b);
            }
        }
    }

    // Discover natural loop bodies; skip any irreducible loop whose body
    // contains a block not dominated by its header.
    let mut loop_stamp = vec![0u32; n];
    let mut stamp = 0u32;
    let mut loops: Vec<NaturalLoop> = Vec::with_capacity(headers.len());
    for h in headers {
        stamp += 1;
        loop_stamp[h] = stamp;
        let mut body = vec![h];
        let mut work = Vec::new();
        for &latch in &latches[h] {
            if loop_stamp[latch] != stamp {
                loop_stamp[latch] = stamp;
                body.push(latch);
                work.push(latch);
            }
        }
        let mut reducible = true;
        while let Some(cur) = work.pop() {
            if !dominates(h, cur) {
                reducible = false;
                break;
            }
            for &p in &reach_preds[cur] {
                if loop_stamp[p] != stamp {
                    loop_stamp[p] = stamp;
                    body.push(p);
                    work.push(p);
                }
            }
        }
        if reducible {
            loops.push(NaturalLoop { header: h, body });
        }
    }
    if loops.is_empty() {
        return f;
    }

    // Sort outermost-first to build the loop nesting tree, then process in
    // reverse (innermost-first).
    loops.sort_by_key(|l| (dom_depth[l.header], rpo_pos[l.header]));
    let mut block_loop: Vec<Option<usize>> = vec![None; n];
    let mut parent_loop: Vec<Option<usize>> = vec![None; loops.len()];
    for (i, l) in loops.iter().enumerate() {
        parent_loop[i] = block_loop[l.header];
        for &b in &l.body {
            block_loop[b] = Some(i);
        }
    }

    // Map each SSA value to the block that defines it.
    let mut def_block = vec![0usize; f.types.len()];
    for (b, block) in f.blocks.iter().enumerate() {
        for &p in &block.params {
            def_block[p.0] = b;
        }
        for inst in &block.instructions {
            for &r in &inst.results {
                def_block[r.0] = b;
            }
        }
    }

    // Topological sort key for blocks in a loop body: original blocks get
    // `(rpo_pos[b], usize::MAX)`, while newly created preheaders for `header`
    // get `(rpo_pos[header], sub)` so they sort right before `header`.
    let mut rpo_key: Vec<(usize, usize)> = rpo_pos.iter().map(|&p| (p, usize::MAX)).collect();
    let mut next_sub = 0usize;
    let mut hoist_stamp = vec![0u32; f.types.len()];

    for i in (0..loops.len()).rev() {
        let header = loops[i].header;
        stamp += 1;
        for &b in &loops[i].body {
            loop_stamp[b] = stamp;
        }

        // Collect all outside predecessors of `header`.
        let outside_preds: Vec<usize> = all_preds[header]
            .iter()
            .copied()
            .filter(|&p| loop_stamp[p] != stamp)
            .collect();
        if outside_preds.is_empty() {
            continue;
        }

        // Sort body blocks in topological (RPO) order so one forward pass
        // finds all transitively invariant instructions in dependency order.
        loops[i].body.sort_by_key(|&b| rpo_key[b]);

        let has_writes = loops[i].body.iter().any(|&b| {
            f.blocks[b].instructions.iter().any(|inst| {
                matches!(
                    inst.op,
                    Op::Store { .. } | Op::Call { .. } | Op::System { .. }
                )
            })
        });

        let mut to_hoist: Vec<(usize, usize)> = Vec::new();
        let mut has_non_constant = false;
        for &b in &loops[i].body {
            let mut seen_trapping = false;
            for (idx, inst) in f.blocks[b].instructions.iter().enumerate() {
                let hoistable = if safe_pure(&inst.op) {
                    true
                } else if matches!(inst.op, Op::Load { .. }) {
                    b == header && !has_writes && !seen_trapping
                } else {
                    false
                };
                let invariant = hoistable
                    && inst.op.operands().all(|v| {
                        let def = def_block[v.0];
                        loop_stamp[def] != stamp || hoist_stamp[v.0] == stamp
                    });
                if invariant {
                    if !matches!(inst.op, Op::Constant(_)) {
                        has_non_constant = true;
                    }
                    for &r in &inst.results {
                        hoist_stamp[r.0] = stamp;
                    }
                    to_hoist.push((b, idx));
                } else if b == header && may_trap(&inst.op) {
                    seen_trapping = true;
                }
            }
        }
        if !has_non_constant {
            continue;
        }

        // Extract hoisted instructions in dependency order.
        let mut hoisted_insts: Vec<Instruction> = Vec::with_capacity(to_hoist.len());
        let mut cursor = 0;
        while cursor < to_hoist.len() {
            let b = to_hoist[cursor].0;
            let start = cursor;
            while cursor < to_hoist.len() && to_hoist[cursor].0 == b {
                cursor += 1;
            }
            let indices = &to_hoist[start..cursor];
            let mut next = 0;
            let old = std::mem::take(&mut f.blocks[b].instructions);
            let mut kept = Vec::with_capacity(old.len() - indices.len());
            for (idx, inst) in old.into_iter().enumerate() {
                if next < indices.len() && indices[next].1 == idx {
                    hoisted_insts.push(inst);
                    next += 1;
                } else {
                    kept.push(inst);
                }
            }
            f.blocks[b].instructions = kept;
        }

        // Reuse the unique outside predecessor if it is reachable and jumps
        // unconditionally to `header`; otherwise create a dedicated preheader.
        let can_reuse = outside_preds.len() == 1
            && dom_in[outside_preds[0]] != 0
            && matches!(f.blocks[outside_preds[0]].end, End::Jump(_));

        if can_reuse {
            let preheader = outside_preds[0];
            for inst in &hoisted_insts {
                for &r in &inst.results {
                    def_block[r.0] = preheader;
                }
            }
            f.blocks[preheader].instructions.extend(hoisted_insts);
        } else {
            let preheader = f.blocks.len();
            for inst in &hoisted_insts {
                for &r in &inst.results {
                    def_block[r.0] = preheader;
                }
            }
            let outside_jumps: usize = outside_preds
                .iter()
                .map(|&p| {
                    jumps(&f.blocks[p].end)
                        .iter()
                        .filter(|j| j.block == header)
                        .count()
                })
                .sum();
            let block = if outside_jumps == 1 {
                let mut forwarded_args = Vec::new();
                for j in jumps_mut(&mut f.blocks[outside_preds[0]].end) {
                    if j.block == header {
                        j.block = preheader;
                        forwarded_args = std::mem::take(&mut j.args);
                        break;
                    }
                }
                Block {
                    params: Vec::new(),
                    instructions: hoisted_insts,
                    end: End::Jump(Jump {
                        block: header,
                        args: forwarded_args,
                    }),
                }
            } else {
                let mut p_params = Vec::with_capacity(f.blocks[header].params.len());
                for &hp in &f.blocks[header].params {
                    let v = Value(f.types.len());
                    f.types.push(f.types[hp.0]);
                    def_block.push(preheader);
                    hoist_stamp.push(0);
                    p_params.push(v);
                }
                for &p in &outside_preds {
                    for j in jumps_mut(&mut f.blocks[p].end) {
                        if j.block == header {
                            j.block = preheader;
                        }
                    }
                }
                Block {
                    params: p_params.clone(),
                    instructions: hoisted_insts,
                    end: End::Jump(Jump {
                        block: header,
                        args: p_params,
                    }),
                }
            };
            f.blocks.push(block);
            loop_stamp.push(0);
            rpo_key.push((rpo_pos[header], next_sub));
            next_sub += 1;

            // The new preheader lives inside every enclosing outer loop.
            let mut cur = parent_loop[i];
            while let Some(outer) = cur {
                loops[outer].body.push(preheader);
                cur = parent_loop[outer];
            }
        }
    }

    f
}
