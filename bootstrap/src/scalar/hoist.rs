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

use std::collections::HashMap;

use super::common::dominated;
use super::graph::{self, jumps, jumps_mut};
use super::{Binary, Block, Constant, End, Function, Instruction, Jump, Op, Program, Type, Value};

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

struct LoopInfo {
    loops: Vec<NaturalLoop>,
    parent_loop: Vec<Option<usize>>,
    all_preds: Vec<Vec<usize>>,
    dom_in: Vec<usize>,
    rpo_pos: Vec<usize>,
    loop_stamp: Vec<u32>,
    stamp: u32,
}

/// Discovers all reducible natural loops in `f`, sorted outermost-first so
/// iterating in reverse visits loops innermost-first. Returns `None` if `f`
/// has no reducible natural loops.
fn find_loops(f: &Function) -> Option<LoopInfo> {
    let n = f.blocks.len();
    if n <= 1 {
        return None;
    }
    let order = graph::reverse_postorder(f);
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
        return None;
    }

    let children = dominated(f);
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
        return None;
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
        return None;
    }

    // Sort outermost-first to build the loop nesting tree, then callers
    // process in reverse (innermost-first).
    loops.sort_by_key(|l| (dom_depth[l.header], rpo_pos[l.header]));
    let mut block_loop: Vec<Option<usize>> = vec![None; n];
    let mut parent_loop: Vec<Option<usize>> = vec![None; loops.len()];
    for (i, l) in loops.iter().enumerate() {
        parent_loop[i] = block_loop[l.header];
        for &b in &l.body {
            block_loop[b] = Some(i);
        }
    }

    Some(LoopInfo {
        loops,
        parent_loop,
        all_preds,
        dom_in,
        rpo_pos,
        loop_stamp,
        stamp,
    })
}

/// Whether the unique outside predecessor of a loop header can be reused as
/// its preheader directly without creating a new block.
fn can_reuse_preheader(f: &Function, dom_in: &[usize], outside_preds: &[usize]) -> bool {
    outside_preds.len() == 1
        && dom_in[outside_preds[0]] != 0
        && matches!(f.blocks[outside_preds[0]].end, End::Jump(_))
}

/// Places `hoisted_insts` into the loop's preheader (reusing the unique
/// outside predecessor if possible, otherwise creating a new preheader block).
/// Returns `(preheader_block, added_param_count)`.
fn place_in_preheader(
    f: &mut Function,
    info: &mut LoopInfo,
    loop_idx: usize,
    outside_preds: &[usize],
    hoisted_insts: Vec<Instruction>,
    rpo_key: &mut Vec<(usize, usize)>,
    next_sub: &mut usize,
) -> (usize, usize) {
    let header = info.loops[loop_idx].header;
    if can_reuse_preheader(f, &info.dom_in, outside_preds) {
        let preheader = outside_preds[0];
        f.blocks[preheader].instructions.extend(hoisted_insts);
        return (preheader, 0);
    }

    let preheader = f.blocks.len();
    let outside_jumps: usize = outside_preds
        .iter()
        .map(|&p| {
            jumps(&f.blocks[p].end)
                .iter()
                .filter(|j| j.block == header)
                .count()
        })
        .sum();
    let (block, added_params) = if outside_jumps == 1 {
        let mut forwarded_args = Vec::new();
        for j in jumps_mut(&mut f.blocks[outside_preds[0]].end) {
            if j.block == header {
                j.block = preheader;
                forwarded_args = std::mem::take(&mut j.args);
                break;
            }
        }
        (
            Block {
                params: Vec::new(),
                instructions: hoisted_insts,
                end: End::Jump(Jump {
                    block: header,
                    args: forwarded_args,
                }),
            },
            0,
        )
    } else {
        let mut p_params = Vec::with_capacity(f.blocks[header].params.len());
        for &hp in &f.blocks[header].params {
            let v = Value(f.types.len());
            f.types.push(f.types[hp.0]);
            p_params.push(v);
        }
        let added = p_params.len();
        for &p in outside_preds {
            for j in jumps_mut(&mut f.blocks[p].end) {
                if j.block == header {
                    j.block = preheader;
                }
            }
        }
        (
            Block {
                params: p_params.clone(),
                instructions: hoisted_insts,
                end: End::Jump(Jump {
                    block: header,
                    args: p_params,
                }),
            },
            added,
        )
    };
    f.blocks.push(block);
    info.dom_in.push(1);
    info.loop_stamp.push(0);
    rpo_key.push((info.rpo_pos[header], *next_sub));
    *next_sub += 1;

    // The new preheader lives inside every enclosing outer loop.
    let mut cur = info.parent_loop[loop_idx];
    while let Some(outer) = cur {
        info.loops[outer].body.push(preheader);
        cur = info.parent_loop[outer];
    }
    (preheader, added_params)
}

fn hoisted(mut f: Function) -> Function {
    let Some(mut info) = find_loops(&f) else {
        return f;
    };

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
    let mut rpo_key: Vec<(usize, usize)> = info.rpo_pos.iter().map(|&p| (p, usize::MAX)).collect();
    let mut next_sub = 0usize;
    let mut hoist_stamp = vec![0u32; f.types.len()];

    for i in (0..info.loops.len()).rev() {
        let header = info.loops[i].header;
        info.stamp += 1;
        let stamp = info.stamp;
        for &b in &info.loops[i].body {
            info.loop_stamp[b] = stamp;
        }

        // Collect all outside predecessors of `header`.
        let outside_preds: Vec<usize> = info.all_preds[header]
            .iter()
            .copied()
            .filter(|&p| info.loop_stamp[p] != stamp)
            .collect();
        if outside_preds.is_empty() {
            continue;
        }

        // Sort body blocks in topological (RPO) order so one forward pass
        // finds all transitively invariant instructions in dependency order.
        info.loops[i].body.sort_by_key(|&b| rpo_key[b]);

        let has_writes = info.loops[i].body.iter().any(|&b| {
            f.blocks[b].instructions.iter().any(|inst| {
                matches!(
                    inst.op,
                    Op::Store { .. } | Op::Call { .. } | Op::System { .. }
                )
            })
        });

        let mut to_hoist: Vec<(usize, usize)> = Vec::new();
        let mut has_non_constant = false;
        for &b in &info.loops[i].body {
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
                        info.loop_stamp[def] != stamp || hoist_stamp[v.0] == stamp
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

        let results: Vec<Value> = hoisted_insts
            .iter()
            .flat_map(|inst| inst.results.iter().copied())
            .collect();
        let (preheader, added_params) = place_in_preheader(
            &mut f,
            &mut info,
            i,
            &outside_preds,
            hoisted_insts,
            &mut rpo_key,
            &mut next_sub,
        );
        for r in results {
            def_block[r.0] = preheader;
        }
        for _ in 0..added_params {
            def_block.push(preheader);
            hoist_stamp.push(0);
        }
    }

    f
}

/// Hoists target-selected `Op::Constant` instructions (such as static data
/// addresses and large immediates that cannot be embedded in instructions) out
/// of natural loops into their preheaders, deduplicating identical
/// `(Constant, Type)` pairs within each loop.
///
/// Intended to run in a backend after `rematerialized`, before register
/// allocation. Returns the updated function and a per-value mask indicating
/// which constant values are pinned in loop preheaders (so the backend gives
/// them homes rather than re-materializing them inside the loop).
pub fn hoist_constants(
    mut f: Function,
    should_hoist: impl Fn(&Function, usize, Value, &Constant) -> bool,
) -> (Function, Vec<bool>) {
    let Some(mut info) = find_loops(&f) else {
        let n = f.types.len();
        return (f, vec![false; n]);
    };

    let mut rpo_key: Vec<(usize, usize)> = info.rpo_pos.iter().map(|&p| (p, usize::MAX)).collect();
    let mut next_sub = 0usize;
    let mut hoisted = vec![false; f.types.len()];

    for i in (0..info.loops.len()).rev() {
        let header = info.loops[i].header;
        info.stamp += 1;
        let stamp = info.stamp;
        for &b in &info.loops[i].body {
            info.loop_stamp[b] = stamp;
        }

        let outside_preds: Vec<usize> = info.all_preds[header]
            .iter()
            .copied()
            .filter(|&p| info.loop_stamp[p] != stamp)
            .collect();
        if outside_preds.is_empty() {
            continue;
        }

        info.loops[i].body.sort_by_key(|&b| rpo_key[b]);

        // Seed deduplication from the unique reused preheader so a constant
        // already materialized there is not emitted twice.
        let mut seen: HashMap<(Constant, Type), Value> = HashMap::new();
        if can_reuse_preheader(&f, &info.dom_in, &outside_preds) {
            let preheader = outside_preds[0];
            for inst in &f.blocks[preheader].instructions {
                if let (Op::Constant(c), [r]) = (&inst.op, &inst.results[..]) {
                    seen.entry((*c, f.types[r.0])).or_insert(*r);
                }
            }
        }

        // `(block_idx, inst_idx, keep_in_preheader)` sorted by `(block_idx, inst_idx)`.
        let mut selected: Vec<(usize, usize, bool)> = Vec::new();
        let mut renames: HashMap<Value, Value> = HashMap::new();
        let mut need_preheader = false;
        for &b in &info.loops[i].body {
            for (idx, inst) in f.blocks[b].instructions.iter().enumerate() {
                let (Op::Constant(c), [r]) = (&inst.op, &inst.results[..]) else {
                    continue;
                };
                if !hoisted[r.0] && !should_hoist(&f, b, *r, c) {
                    continue;
                }
                let key = (*c, f.types[r.0]);
                if let Some(&canonical) = seen.get(&key) {
                    hoisted[canonical.0] = true;
                    renames.insert(*r, canonical);
                    selected.push((b, idx, false));
                } else {
                    seen.insert(key, *r);
                    hoisted[r.0] = true;
                    need_preheader = true;
                    selected.push((b, idx, true));
                }
            }
        }
        if selected.is_empty() {
            continue;
        }

        // Remove selected instructions from loop blocks, collecting those that
        // move into the preheader.
        let mut hoisted_insts: Vec<Instruction> = Vec::new();
        let mut cursor = 0;
        while cursor < selected.len() {
            let b = selected[cursor].0;
            let start = cursor;
            while cursor < selected.len() && selected[cursor].0 == b {
                cursor += 1;
            }
            let slice = &selected[start..cursor];
            let mut next = 0;
            let old = std::mem::take(&mut f.blocks[b].instructions);
            let mut kept = Vec::with_capacity(old.len() - slice.len());
            for (idx, inst) in old.into_iter().enumerate() {
                if next < slice.len() && slice[next].1 == idx {
                    if slice[next].2 {
                        hoisted_insts.push(inst);
                    }
                    next += 1;
                } else {
                    kept.push(inst);
                }
            }
            f.blocks[b].instructions = kept;
        }

        if !renames.is_empty() {
            let by = |v: Value| renames.get(&v).copied().unwrap_or(v);
            for &b in &info.loops[i].body {
                for inst in &mut f.blocks[b].instructions {
                    inst.op.rename(&by);
                }
                graph::rename_end(&mut f.blocks[b].end, &by);
            }
        }

        if need_preheader {
            let (_, added_params) = place_in_preheader(
                &mut f,
                &mut info,
                i,
                &outside_preds,
                hoisted_insts,
                &mut rpo_key,
                &mut next_sub,
            );
            hoisted.resize(hoisted.len() + added_params, false);
        }
    }

    (f, hoisted)
}
